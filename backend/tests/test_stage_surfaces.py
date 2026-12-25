import asyncio
import unittest
from concurrent.futures import Future
from unittest import mock

import numpy as np
from PIL import Image

from test_stage_sandbox import StageTest, common, director, painter
from test_stage_space import JOURNEY, PALETTE, PARTS, dressed

import song_space
import surfaces
import tile_index


class SurfaceTest(StageTest):
    def setUp(self):
        super().setUp()
        self.jobs = {}

        def submit(work, key, words):
            job = self.jobs[key] = Future()
            self.addCleanup(job.cancel)
            return job

        pause = mock.patch.object(surfaces._worker, 'submit', side_effect=submit)
        self.submit = pause.start()
        self.addCleanup(pause.stop)

    def scene(self, lines, **more):
        told = {'link': None, 'thing': '', 'told': 'an old palace'}
        plan = dressed(lines, place='palace', **more)
        return song_space.chain([], [(PARTS[0], told, plan)])[0]

    def test_a_pattern_is_chosen_for_each_solid_not_the_light_or_letters(self):
        scene = self.scene('TEXTURE floor: river-pebbles\nTEXTURE body: oak-grain\nTEXTURE trim: verdigris\nTEXTURE board: silk\nTEXTURE lamp: wax')
        self.assertEqual({role: m['tile'] for role, m in scene['matters'].items() if 'tile' in m},
                         {'floor': '/tiles/river-pebbles.webp', 'body': '/tiles/oak-grain.webp', 'trim': '/tiles/verdigris.webp'})
        self.assertEqual(('wood', 'rust'), (scene['matters']['body']['kind'], scene['matters']['trim']['kind']))
        self.submit.assert_not_called()

    def test_only_material_names_and_real_surfaces(self):
        for bad in ('../name', 'https://host/image', 'a' * 200, 'too-many-different-words-in-this-name', 'plain'):
            self.assertNotIn('tile', self.scene('TEXTURE floor: ' + bad)['matters']['floor'])
        for kind in ('checker', 'lacquer', 'water', 'led', 'glass', 'light', 'squares'):
            scene = self.scene('')
            floor = scene['matters']['floor']
            floor.update(kind=kind, tile='/tiles/terrazzo.webp')
            scene['patterns'] = {'floor': 'oak-grain'}
            surfaces.dress(scene)
            self.assertEqual('tile' in floor, kind in ('checker', 'lacquer'))
        self.submit.assert_not_called()

    def test_landing_on_a_table_does_not_carry_over_a_pattern_opted_out_of(self):
        first = dressed('TEXTURE body: lime-plaster', place='palace')
        second = dressed('TEXTURE body: plain\nTEXTURE floor: terrazzo', part=1, place='station', mood='noon')
        told = [{'link': 'onto', 'thing': 'table', 'told': 'first'}, {'link': None, 'thing': '', 'told': 'next'}]
        a, b = song_space.chain([], list(zip(PARTS, told, [first, second])))
        self.assertIn('tile', a['matters']['body'])
        self.assertNotIn('tile', b['matters']['body'])
        self.assertEqual((b['matters']['floor']['kind'], b['matters']['floor']['tile']), ('concrete', '/tiles/terrazzo.webp'))
        self.assertEqual(b['sky'], a['sky'])

    def test_a_scene_writer_chooses_a_stored_pattern_without_ordering_it_again(self):
        tile = common.TILES / 'tile-honey-quartz.webp'
        tile.write_bytes((surfaces.LIBRARY / 'travertine.webp').read_bytes())
        self.addCleanup(tile.unlink)
        tile_index.remember('honey-quartz', tile)

        def write(system, question, model, stop):
            if system == song_space.JOURNEY:
                return JOURNEY
            return 'TEXTURE floor: honey-quartz' if 'honey-quartz' in question and 'oak-grain' in question else 'TEXTURE floor: plain'

        async def scenes():
            async for journey, plans in song_space.described('test', PARTS, {}, {}, '#eeeeee', PALETTE, seen=None, past=[], wishes='', model='test', ask=write):
                pass
            return song_space.chain([], [(p, journey['scenes'][k], plans[k]) for k, p in enumerate(PARTS)])

        self.assertEqual(asyncio.run(scenes())[0]['matters']['floor']['tile'], '/media/tiles/' + tile.name)
        self.submit.assert_not_called()

    def test_same_missing_pattern_shares_a_job_and_retries_after_failure_or_cancellation(self):
        key = 'tile-woven-bamboo.webp'
        path = common.TILES / key
        for _ in range(2):
            floor = self.scene('TEXTURE floor: woven-bamboo')['matters']['floor']
            self.assertEqual(floor['tile'], '/media/tiles/' + key)
            self.assertFalse(path.exists())
        self.submit.assert_called_once()
        self.assertIs(painter.job(path), self.jobs[key])
        self.jobs[key].set_exception(OSError('no painter'))
        self.assertIsNone(painter.job(path))
        self.scene('TEXTURE floor: woven-bamboo')
        self.jobs[key].cancel()
        self.scene('TEXTURE floor: woven-bamboo')
        self.assertEqual(self.submit.call_count, 3)
        self.assertFalse(painter.job(path).done())

    def test_a_closed_viewer_does_not_cancel_the_other_scenes_painting(self):
        self.scene('TEXTURE floor: silver-flake')
        key = 'tile-silver-flake.webp'

        async def two_viewers():
            a, b = [asyncio.create_task(director.being_made(common.TILES / key)) for _ in range(2)]
            await asyncio.sleep(0)
            a.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await a
            self.assertFalse(self.jobs[key].cancelled())
            self.jobs[key].set_result(None)
            await b

        asyncio.run(two_viewers())

    def test_a_full_queue_leaves_the_existing_material_and_still_accepts_known_patterns(self):
        for name in ('red', 'blue', 'green', 'pink', 'gold', 'black'):
            self.scene('TEXTURE floor: ' + name + '-cork')
        self.assertNotIn('tile', self.scene('TEXTURE floor: purple-cork')['matters']['floor'])
        self.assertEqual(self.scene('TEXTURE floor: red-cork')['matters']['floor']['tile'], '/media/tiles/tile-red-cork.webp')
        self.assertEqual(self.scene('TEXTURE floor: terrazzo')['matters']['floor']['tile'], '/tiles/terrazzo.webp')
        self.assertEqual(self.submit.call_count, 6)

    def test_only_a_finished_repeat_is_published_and_can_be_regenerated_after_eviction(self):
        key = 'tile-cork-specks.webp'
        path = common.TILES / key
        raw = common.MATERIALS / 'temporary.png'
        self.addCleanup(path.unlink, missing_ok=True)
        self.addCleanup(raw.unlink, missing_ok=True)
        written = set()

        def resident(graph, front):
            self.assertFalse(front)
            prefix = graph['out']['inputs']['filename_prefix']
            if prefix not in written:
                Image.fromarray(np.random.default_rng(8).integers(0, 256, (128, 128, 3), dtype=np.uint8)).save(raw)
                written.add(prefix)
            return prefix

        with mock.patch.object(painter, 'order', resident), mock.patch.object(painter, 'PAINTED', common.MATERIALS), \
                mock.patch.object(painter, 'develop', return_value={'out': {'images': [{'filename': raw.name}]}}):
            with mock.patch.object(surfaces, 'seamless', side_effect=ValueError('interrupted')), self.assertRaises(ValueError):
                surfaces.generate(key, 'cork specks')
            self.assertFalse(path.exists() or raw.exists() or path.with_suffix('.webp.part').exists())
            for _ in range(2):
                surfaces.generate(key, 'cork specks')
                with Image.open(path) as im:
                    self.assertEqual(im.size, (surfaces.SIDE, surfaces.SIDE))
                self.assertFalse(raw.exists())
                path.unlink()

    def test_bundled_patterns_have_detail_and_repeat_across_both_edges(self):
        for name in surfaces.PATTERNS:
            with self.subTest(name=name), Image.open(surfaces.LIBRARY / f'{name}.webp') as image:
                self.assertEqual(image.size, (surfaces.SIDE, surfaces.SIDE))
                light = np.asarray(image.convert('L'), dtype=np.float32)
                self.assertGreater(light.std(), 2)
                for a in (light, light.T):
                    self.assertLess(np.abs(a[0] - a[-1]).mean(), 2 + np.abs(np.diff(a, axis=0)).mean() * 1.5)


if __name__ == '__main__':
    unittest.main()
