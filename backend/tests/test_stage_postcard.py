import asyncio
import time
from unittest import mock

from test_stage_sandbox import StageTest, common, painter

import foresight
import postcard
from cues import attr


class PostcardTest(StageTest):
    def test_one_square_and_one_performer_across_folds(self):
        store = foresight.Store(common.DATA / 'fold.json')
        tall, wide = dict(w=475, h=751), dict(w=1088, h=821)
        now = dict(kind='winter', light='night')
        store.worlds = [foresight.World('winter', 'old', foresight.shape(tall), time.time(), ['<cue/>'])]

        async def landscape(stream):
            stream.cues = ['<cue picture="Night over a bridge" side="left"></cue>']
            return True

        def paint(key, prompt, size):
            self.assertEqual(size, (1536, 1536))
            (common.MATERIALS / key).write_bytes(b'landscape')

        async def show():
            with mock.patch.object(store, 'draw', landscape), mock.patch.object(foresight, 'moment', return_value=now), mock.patch.object(painter, 'paint', side_effect=paint) as sent:
                first = await foresight.ambient(tall, None, store, 'test')
                self.assertIsNotNone(first)
                self.assertIsNone(await foresight.ambient(wide, None, store, 'test'))
                self.assertEqual(sent.call_count, 1)
                return first

        scene = asyncio.run(show())
        self.assertIs(store.world(wide), scene)
        self.assertIsNone(store.world(wide, 'elsewhere'))
        self.assertEqual(foresight.Store(store.path).world(tall).cues, scene.cues)
        self.assertEqual([attr(c, 'place') for c in scene.cues if attr(c, 'op') == 'velody'], ['perch left high'])
        self.assertEqual([attr(c, 'place') for c in scene.cues if attr(c, 'layer') == 'back'], ['full'])

    def test_a_failed_picture_does_not_erase_the_last_landscape(self):
        store = foresight.Store(common.DATA / 'failed.json')
        old = foresight.World('day', '', None, 0, ['<cue/>'])
        store.worlds = [old]
        missing = foresight.World('night', '', None, 0, ['<cue><figure data-material="pic-missing.webp"></figure></cue>'])
        with mock.patch.object(foresight, 'moment', return_value={'kind': 'night'}), mock.patch.object(foresight, 'imagine', return_value=missing):
            self.assertIsNone(asyncio.run(foresight.ambient({}, None, store, 'test')))
        self.assertIs(store.world({}), old)
        self.assertTrue(old.cues)

    def test_only_landscape_words_go_to_the_painter(self):
        with mock.patch.object(painter, 'ask', return_value='pic-boat.webp'):
            _, scene = postcard.compose('<cue picture="A lake &amp; forest" side="right" perch="boat"><button>wrong</button></cue>', False)
        self.assertNotIn('wrong', ''.join(scene))
        self.assertEqual([attr(c, 'place') for c in scene if attr(c, 'layer') in ('front', 'art')], ['perch right low'] * 2)
        self.assertEqual(attr(scene[-1], 'place'), 'perch right low')

    def test_interval_does_not_delay_a_change_of_light_or_weather(self):
        store = foresight.Store(common.DATA / 'time.json')
        old = foresight.World('morning', '', None, time.time() - 1200, ['<cue/>'])
        store.worlds = [old]
        now = {'kind': 'morning'}
        with mock.patch.object(foresight, 'moment', return_value=now), mock.patch.object(foresight, 'imagine', return_value=None) as draw:
            for minutes in [120, 0, '15', 1, 40]:
                asyncio.run(foresight.ambient({'postcardMinutes': minutes}, None, store, 'test'))
            draw.assert_not_awaited()
            asyncio.run(foresight.ambient({'postcardMinutes': 15}, None, store, 'test'))
            draw.assert_awaited_once()
            now['kind'] = 'sunset'
            asyncio.run(foresight.ambient({'postcardMinutes': 120}, None, store, 'test'))
            self.assertEqual(draw.await_count, 2)

    def test_weather_at_the_local_sunrise(self):
        at = foresight.datetime(2026, 1, 2, 7, 20, tzinfo=foresight.KST)
        weather = dict(sunrise=at.timestamp() + 600, sunset=at.timestamp() + 36000, weather_code=71, temperature_2m=-4.2)
        now = foresight.describe(at, 37, 127, '', weather, [])
        self.assertEqual('first light', now['light'])
        self.assertEqual({'sunrise': '07:30', 'sunset': '17:20'}, now['local_sun'])
        self.assertEqual(('snow', 'freezing'), (now['conditions'], now['temperature']))
        self.assertNotEqual(now['kind'], foresight.describe(at, 37, 127, '', {**weather, 'temperature_2m': 3}, [])['kind'])
