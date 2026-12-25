"""A made-up trio on a silent three-second recording. Whoever sings, leads and is filmed are different people."""
import json
import sqlite3
import stat
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from copy import deepcopy
from pathlib import Path
from unittest import mock

import numpy as np

from test_stage_dance_review import rehearsal
from test_stage_sandbox import StageTest

import editions
import motion

SONG, STAGE = 'test', 'first'
TRACK = {'id': SONG, 'duration_ms': 3400}  # a platform that tells other seconds than the file has


def manifest():
    def picture(name, kind):
        return {'id': name, 'type': kind, 'status': 'analysed', 'where': f'synthetic:{name}', 'origin': name, 'offset': 1.5, 'performance': STAGE, 'from': 0, 'till': 90}

    def member(name, shoe, accent):
        return {'id': name, 'stage_name': f'Drop {name}', 'local_name': f'방울 {name}', 'aliases': [], 'shoe': shoe, 'accent': accent,
                'seen': [{'source': s, 'by': 'shoes', 'certainty': 'confirmed'} for s in ('tv', 'hall')]}

    def role(name, members, lo, hi, sources, **more):
        return {'role': name, 'members': members, 'from': lo, 'till': hi, 'sources': sources, 'certainty': 'confirmed', **more}

    both, all_ = ['tv', 'hall'], {'from': 0, 'till': 90}
    return {
        'version': 1, 'recording': {'id': SONG, 'title': 'Silence', 'artist': 'The Drops', 'duration_ms': 3000, 'frames': 90}, 'edition': STAGE,
        'roster': {'version': 1, 'sources': ['notes'], 'members': [member('a', '#ff0000', '#ffffff'), member('b', '#00ff00', '#ffffff'), member('c', '#0000ff', '#ffffff')]},
        'sources': [picture('tv', 'broadcast'), picture('hall', 'wide'), picture('solo', 'individual'), picture('other', 'individual'),
                    {'id': 'notes', 'type': 'credits', 'status': 'analysed', 'where': 'synthetic:notes', 'origin': 'notes'},
                    {'id': 'sound', 'type': 'recording', 'status': 'analysed', 'where': 'synthetic:sound', 'origin': 'sound'}],
        'roles': [role('vocal', ['c'], 0, 50, ['notes', 'sound'], basis='heard'), role('harmony', ['a', 'b'], 40, 60, ['notes', 'sound'], basis='credits'),
                  role('dance', ['a', 'b'], 0, 90, both), role('dance', ['c'], 30, 90, both), role('centre', ['a'], 0, 30, both), role('centre', ['b'], 30, 90, both),
                  role('camera', ['a', 'b'], 0, 30, ['tv']), role('camera', ['a', 'b', 'c'], 30, 60, ['tv']), role('camera', ['a'], 60, 90, ['tv'])],
        'instrumental': [{'from': 60, 'till': 90, 'sources': ['sound']}],
        'coverage': {'voice': [{**all_, 'sources': ['notes', 'sound']}], 'dance': [{**all_, 'sources': both}], 'centre': [{**all_, 'sources': both}], 'camera': [{**all_, 'sources': ['tv']}]},
        'facts': [{'text': 'the trio met in a test', 'sources': []}]}


class LedgerTest(StageTest):
    def setUp(self):
        super().setUp()
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / 'take.js').write_text("import { Body } from './body.js';\nimport('./late.js');")
        (self.root / 'body.js').write_text('export class Body {}')
        (self.root / 'late.js').write_text('')
        self.enterContext(mock.patch.multiple(editions, DATABASE=self.root / 'private/stage-library.sqlite3', WEB=self.root))
        self.m = manifest()

    def rehearse(self):
        """(reference, what was drawn, package) of a trio that does as it is told."""
        ref = rehearsal() | {'sources': ['tv', 'hall']}
        got = deepcopy(ref)
        members = []
        for p in self.m['roster']['members']:
            actor, on = got['actors'][p['id']], 30 if p['id'] == 'c' else 0
            rows = np.zeros((90, motion.SIZE))
            rows[:, 4:] = motion.unit(actor['bones']).reshape(90, -1)
            table = motion.pack(rows)
            actor['bones'] = motion.unpack(table)[:, 4:].reshape(actor['bones'].shape)
            members.append({'id': p['id'], 'shoe': p['shoe'], 'accent': p['accent'], 'on': [[on, 90]], 'root': actor['root'].tolist(), 'table': table})
        camera = {'rail': got['camera']['rail'].tolist(), 'shot': got['camera']['shot'].tolist(), 'aim': [[0, .5, 0]] * 90}
        package = {'version': 1, 'recording': SONG, 'edition': STAGE, 'frames': 90, 'fps': 30, 'members': members, 'camera': camera, 'roles': editions.roles(self.m)}
        got['camera']['aim'] = np.array(camera['aim'])
        return ref, got | {'package': editions.digest(package), 'renderer': editions.renderer()}, package

    def judge(self, ref, got, package):
        return editions.review(SONG, STAGE, ref, got, package)

    def staged(self):
        editions.save(self.m)
        shown = self.rehearse()
        result = self.judge(*shown)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        editions.approve(SONG, STAGE, result['digest'])
        self.assertEqual(editions.playable(TRACK), shown[2])
        return shown, result

    def rules(self):
        return {b['rule'] for b in editions.missing(SONG, STAGE)}

    def test_only_the_operator_lets_a_passed_package_on_stage(self):
        self.assertIsNone(editions.playable(TRACK))
        editions.save(self.m)
        self.assertEqual(editions.load(SONG, STAGE), self.m)
        self.assertEqual(self.rules(), {'not_reviewed'})
        shown = self.rehearse()
        result = self.judge(*shown)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        self.assertEqual([(b['stage'], b['what']) for b in editions.missing(SONG, STAGE)], [('approval', result['digest'])])
        self.assertIsNone(editions.playable(TRACK))
        with self.assertRaises(ValueError):
            editions.approve(SONG, STAGE, result['package'])
        editions.approve(SONG, STAGE, result['digest'])
        self.assertEqual(editions.missing(SONG, STAGE), [])
        self.assertEqual(editions.playable(TRACK), shown[2])
        for other in ({'id': 'remix'}, {'duration_ms': 4000}, {'duration_ms': 0}, {'duration_ms': None}, {'edition': 'second'}):
            with self.subTest(other=other):
                self.assertIsNone(editions.playable(TRACK | other))

    def test_a_new_revision_is_not_approved_even_when_it_goes_back(self):
        shown, result = self.staged()
        self.assertEqual(editions.save(self.m)['revision'], 1)
        self.assertIsNotNone(editions.playable(TRACK))
        changed = deepcopy(self.m)
        changed['facts'] = []
        self.assertEqual(editions.save(changed)['revision'], 2)
        self.assertIsNone(editions.playable(TRACK))
        self.assertEqual(editions.save(self.m)['revision'], 3)
        self.assertIsNone(editions.playable(TRACK))
        with self.assertRaises(ValueError):
            editions.approve(SONG, STAGE, result['digest'])
        editions.approve(SONG, STAGE, self.judge(*shown)['digest'])
        self.assertIsNotNone(editions.playable(TRACK))

    def test_another_renderer_or_other_rules_need_another_review(self):
        self.staged()
        with mock.patch.object(editions.dance_review, 'RULESET', -1):
            self.assertIsNone(editions.playable(TRACK))
        for name in ('body.js', 'late.js'):
            with self.subTest(name):
                before = (self.root / name).read_text()
                (self.root / name).write_text(before + '// deeper')
                self.assertIsNone(editions.playable(TRACK))
                self.assertEqual(self.rules(), {'stale_review'})
                (self.root / name).write_text(before)
                self.assertIsNotNone(editions.playable(TRACK))

    def test_the_rehearsal_includes_the_worker_shape_and_overlays(self):
        self.staged()
        for name in ('bake.js', 'core.wasm', 'stage.js', 'index.html', 'player.css'):
            with self.subTest(name):
                file = self.root / name
                file.write_bytes(b'\x00\xff' if name.endswith('.wasm') else b'changed')
                self.assertIsNone(editions.playable(TRACK))
                self.assertEqual(self.rules(), {'stale_review'})
                file.unlink()
                self.assertIsNotNone(editions.playable(TRACK))

    def test_a_worse_second_measurement_withdraws_the_package_but_another_candidate_does_not(self):
        (ref, got, package), _ = self.staged()
        other = deepcopy(package)
        other['camera']['aim'][0] = [1, .5, 0]
        self.assertEqual(self.judge(ref, got | {'package': editions.digest(other)}, other)['verdict'], 'redo')
        self.assertEqual(editions.playable(TRACK), package)
        worse = deepcopy(got)
        worse['actors']['a']['feet'][8, 0, 1] = .2
        self.assertEqual(self.judge(ref, worse, package)['verdict'], 'redo')
        self.assertIsNone(editions.playable(TRACK))

    def test_a_later_success_neither_approves_a_failure_nor_revives_an_approval(self):
        (ref, got, package), first = self.staged()
        worse = deepcopy(got)
        worse['actors']['a']['feet'][8, 0, 1] = .2
        failed = self.judge(ref, worse, package)
        again = self.judge(ref, got, package)
        self.assertEqual((failed['verdict'], again['verdict']), ('redo', 'pass'))
        self.assertNotEqual(first['digest'], again['digest'])  # though the measurements are the same
        for stale in (failed, first):
            with self.assertRaises(ValueError):
                editions.approve(SONG, STAGE, stale['digest'])
        self.assertIsNone(editions.playable(TRACK))
        self.assertEqual([(b['rule'], b['what']) for b in editions.missing(SONG, STAGE)], [('not_approved', again['digest'])])
        editions.approve(SONG, STAGE, again['digest'])
        self.assertEqual(editions.playable(TRACK), package)

    def test_other_rules_of_the_ledger_need_another_review(self):
        self.staged()
        with mock.patch.object(editions, 'RULES', editions.RULES + 1):
            self.assertIsNone(editions.playable(TRACK))
            self.assertEqual(self.rules(), {'stale_review'})

    def test_a_ledger_that_leads_elsewhere_is_not_opened_and_an_open_one_is_closed_to_others(self):
        self.staged()
        editions.DATABASE.chmod(0o644)
        self.assertEqual(editions.load(SONG, STAGE), self.m)
        self.assertEqual(stat.S_IMODE(editions.DATABASE.stat().st_mode), 0o600)
        elsewhere = editions.DATABASE.rename(self.root / 'elsewhere.sqlite3')
        editions.DATABASE.symlink_to(elsewhere)
        self.assertIsNone(editions.playable(TRACK))
        with self.assertRaises(OSError):
            editions.save(self.m)

    def test_a_damaged_package_is_not_played(self):
        self.staged()
        with closing(sqlite3.connect(editions.DATABASE)) as db, db:
            db.execute("UPDATE premium_packages SET package=replace(package, '#ff0000', '#ff0001')")
        self.assertIsNone(editions.playable(TRACK))

    def test_what_was_only_found_is_kept_but_brings_nothing_nearer(self):
        self.m |= {'recording': self.m['recording'] | {'duration_ms': None, 'frames': None}, 'roles': [], 'instrumental': [], 'coverage': dict.fromkeys(editions.COVERED, []),
                   'roster': {'version': 1, 'sources': [], 'members': []}, 'facts': [{'text': 'somebody raps', 'role': 'rap', 'sources': ['clip']}],
                   'sources': [{'id': 'clip', 'type': 'broadcast', 'status': 'discovered', 'where': 'synthetic:clip', 'origin': 'clip'}]}
        editions.save(self.m)
        self.assertEqual(editions.load(SONG, STAGE), self.m)
        self.assertEqual(self.rules(), {'roster', 'roster_source', 'unplaced_role', 'duration'})

    def test_every_hole_in_the_evidence_is_named(self):
        def at(*path, **new):
            def change(m):
                for key in path:
                    m = m[key]
                m.update(new)
            return change

        def second_centre(m):
            m['roles'].append(m['roles'][4] | {'members': ['b'], 'from': 10})

        def two_names_from_two_sources(m):
            m['roles'][0]['sources'] = ['tv', 'sound']
            m['roles'].append(m['roles'][0] | {'members': ['a'], 'sources': ['notes', 'hall']})

        cases = [
            ('role_source', at('sources', 5, origin='notes')),  # a copy is no second witness
            ('role_source', at('sources', 5, status='discovered')),
            ('role_source', at('sources', 1, performance='second')),
            ('role_source', at('sources', 1, performance=None)),
            ('role_source', at('sources', 1, offset=None)),
            ('role_source', at('sources', 1, till=89)),
            ('role_source', at('roles', 2, sources=['solo', 'other'])),  # two, and none sees the group
            ('role_source', at('roles', 6, sources=['hall', 'solo'])),  # no directed picture
            ('role_source', at('roles', 0, sources=[])),
            ('uncertain_role', at('roles', 0, certainty='uncertain')),
            ('conflicting_role', at('roles', 0, rivals=[{'members': ['a'], 'sources': ['tv']}])),
            ('conflicting_role', two_names_from_two_sources),
            ('conflicting_role', second_centre),
            ('missing_speaker', at('roles', 0, members=[])),
            ('no_speaker', at('roles', 1, till=59)),
            ('sung_instrumental', at('roles', 1, till=61)),
            ('instrumental_source', at('instrumental', 0, sources=['notes'])),
            ('not_examined', lambda m: m['coverage'].update(centre=[])),
            ('coverage_source', at('coverage', 'dance', 0, sources=['solo'])),
            ('weak_identity', at('roster', 'members', 1, 'seen', 0, certainty='uncertain')),
            ('ambiguous_name', at('roster', 'members', 1, aliases=['DROP A'])),
            ('palette', at('roster', 'members', 1, shoe='#ff1000')),
            ('no_dance', at('roles', 3, members=['b'])),
            ('unplaced_role', at('facts', 0, role='adlib')),
        ]
        self.assertEqual(editions._blockers(self.m), [])
        for n, (rule, change) in enumerate(cases):
            with self.subTest(rule, n=n):
                m = deepcopy(self.m)
                change(m)
                editions.save(m)
                self.assertIn(rule, self.rules())
        self.assertEqual(self.judge(*self.rehearse())['verdict'], 'incomplete')

    def test_each_weak_claim_is_refused_for_its_own_reason(self):
        def at(*path, **new):
            def change(m):
                for key in path:
                    m = m[key]
                m.update(new)
            return change

        def doubtful_third_look(m):
            m['roster']['members'][0]['seen'].append({'source': 'solo', 'by': 'shoes', 'certainty': 'uncertain'})

        cases = [
            ({'role_source'}, at('roles', 0, sources=['tv', 'hall'], basis='lips')),  # two cameras at one playback do not tell whose voice it is
            ({'role_source'}, at('roles', 0, sources=['tv', 'hall'], basis='credits')),
            ({'role_source'}, at('roles', 0, sources=['tv', 'sound'], basis='credits')),
            ({'role_source'}, at('roles', 0, sources=['tv', 'notes'], basis='heard')),
            ({'role_source'}, at('roles', 0, sources=['notes', 'sound'], basis='lips')),
            (set(), at('roles', 0, sources=['tv', 'sound'], basis='lips')),
            ({'coverage_source'}, at('coverage', 'voice', 0, sources=['tv', 'notes'])),  # nobody listened
            ({'role_source', 'instrumental_source', 'coverage_source'}, at('sources', 5, **{'from': 0, 'till': 50})),  # an excerpt of the sound
            ({'roster_source'}, at('roster', sources=['tv', 'hall'])),
            ({'uncertain_identity'}, doubtful_third_look),
            ({'no_span'}, lambda m: m['roles'].pop(7)),  # examined, and nobody is said to be filmed
            ({'no_span'}, at('roles', 2, **{'from': editions.EDGE})),  # the centre and the camera may be so much earlier
            ({'no_span', 'impossible_role'}, at('roles', 2, **{'from': editions.EDGE + 1})),
            ({'impossible_role'}, at('roles', 4, members=['c'])),  # she is not on yet
            ({'impossible_role'}, at('roles', 6, members=['b', 'c'])),
        ]
        for n, (rules, change) in enumerate(cases):
            with self.subTest(n=n):
                m = deepcopy(self.m)
                change(m)
                editions.save(m)
                self.assertEqual({b['rule'] for b in editions._blockers(m)}, rules)

    def test_a_manifest_that_contradicts_itself_is_not_kept(self):
        def changed(**new):
            return self.m | new

        first, tv = self.m['roles'][0], self.m['sources'][0]
        for n, bad in enumerate([
                changed(roles=[first | {'basis': 'centre'}]), changed(roles=[{k: v for k, v in first.items() if k != 'basis'}]), changed(roles=[first | {'members': ['d']}]),
                changed(roles=[first | {'till': 91}]), changed(roles=[first | {'from': 50}]), changed(roles=[first | {'surely': True}]),
                changed(sources=[*self.m['sources'], tv | {'id': 'again'}]), changed(sources=[*self.m['sources'], tv | {'where': 'synthetic:again'}]),
                changed(recording=self.m['recording'] | {'frames': 100}), changed(facts=[{'text': 'x', 'sources': ['nowhere']}]), changed(version=2)]):
            with self.subTest(n=n), self.assertRaises(ValueError):
                editions.save(bad)
        self.assertIsNone(editions.load(SONG, STAGE))

    def test_a_good_rehearsal_does_not_vouch_for_another_package(self):
        editions.save(self.m)

        def early(p):
            p['members'][2]['on'] = [[29, 90]]

        def aside(p):
            p['members'][0]['root'][50][0] += .1

        def other_dance(p):
            rows = motion.unpack(p['members'][0]['table'])
            rows[:, 4:] = np.roll(rows[:, 4:], 10, axis=0)
            p['members'][0]['table'] = motion.pack(rows)

        def other_way(p):
            p['camera']['rail'][70][0] += 2

        def other_cut(p):
            p['camera']['shot'][30] = 0

        for rule, change in (('package_cast', early), ('package_path', aside), ('package_dance', other_dance), ('package_rail', other_way), ('package_cuts', other_cut)):
            with self.subTest(rule):
                ref, got, package = self.rehearse()
                change(package)
                self.assertIn('other_package', {i['rule'] for i in self.judge(ref, got, package)['issues']})
                got['package'] = editions.digest(package)  # and now it even says that it was this one
                result = self.judge(ref, got, package)
                self.assertEqual((result['verdict'], rule in {i['rule'] for i in result['issues']}), ('redo', True), result['issues'])
                with self.assertRaises(ValueError):
                    editions.approve(SONG, STAGE, result['digest'])

    def test_a_difference_that_overflows_is_no_match(self):
        editions.save(self.m)
        ref, got, package = self.rehearse()
        package['camera']['rail'][10][0] = 1e308
        got['camera']['rail'][10, 0] = -1e308
        got['package'] = editions.digest(package)
        with np.errstate(over='ignore', invalid='ignore'):
            result = self.judge(ref, got, package)
        self.assertIn('package_rail', {i['rule'] for i in result['issues']})

    def test_a_package_of_somebody_else_is_no_package(self):
        editions.save(self.m)
        ref, got, package = self.rehearse()
        spare = package['members'][0]
        for bad in ({'edition': 'second'}, {'frames': 89}, {'members': package['members'][:2]}, {'members': [*package['members'], spare]}, {'roles': package['roles'][1:]},
                    {'members': [spare | {'shoe': '#ff0001'}, *package['members'][1:]]}, {'members': [spare | {'table': spare['table'][4:]}, *package['members'][1:]]},
                    {'members': [spare | {'bends': spare['table']}, *package['members'][1:]]}, {'verdict': 'pass'}):
            with self.subTest(bad=list(bad)), self.assertRaises(ValueError):
                self.judge(ref, got, package | bad)

    def test_the_reference_has_to_be_independent_and_about_the_same_people(self):
        editions.save(self.m)

        def rule(ref, got, package):
            result = self.judge(ref, got, package)
            self.assertNotEqual(result['verdict'], 'pass')
            return {i['rule'] for i in result['issues']}

        ref, got, package = self.rehearse()
        self.assertIn('reference_sources', rule(ref | {'sources': ['solo', 'other']}, got, package))
        self.assertIn('compared_with_itself', rule(ref | {'actors': {who: got['actors'][who] | {'observed': a['observed']} for who, a in ref['actors'].items()}}, got, package))
        self.assertIn('other_renderer', rule(ref, got | {'renderer': 'older'}, package))
        self.assertIn('missing_or_invalid_measurement', rule(ref, {k: v for k, v in got.items() if k != 'package'}, package))
        self.m['roles'][6]['members'] = ['b', 'c']  # c is filmed before she comes on
        editions.save(self.m)
        self.assertTrue({'camera_offstage', 'unprotected_subject'} <= rule(*self.rehearse()))

    def test_a_new_private_ledger_is_opened_by_many_at_once(self):
        def keep(n):
            return editions.save(self.m | {'facts': [{'text': f'fact {n}', 'sources': []}]})['revision']

        with ThreadPoolExecutor(8) as pool:
            self.assertEqual(sorted(pool.map(keep, range(16))), list(range(1, 17)))
        self.assertEqual(stat.S_IMODE(editions.DATABASE.stat().st_mode), 0o600)
        with closing(sqlite3.connect(editions.DATABASE)) as db:
            texts = {json.loads(m)['facts'][0]['text'] for m, in db.execute('SELECT manifest FROM premium_editions')}
            self.assertEqual(len(texts), 16)


if __name__ == '__main__':
    unittest.main()
