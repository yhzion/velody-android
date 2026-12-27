import asyncio
import tempfile
import time
from pathlib import Path
from unittest import mock

import numpy as np
from PIL import Image

from test_stage_sandbox import StageTest, common, painter

import foresight
import postcard
from cues import attr

PAPER, INK, SKY, GROUND = (248, 247, 244), (40, 36, 34), (236, 231, 214), (242, 235, 221)
MAT = (18, 19, 17, 12)  # px of paper on the left, top, right and bottom


def texture(rows: int, cols: int) -> np.ndarray:
    """Grain over soft bands, every pixel far from the paper: no line of it is of one colour."""
    y, x = np.mgrid[:rows, :cols]
    bands = np.stack([40 + y * 0.25, 70 + 30 * np.sin(x / 23), 110 + 40 * np.cos(y / 31)], axis=-1)
    return (bands + np.random.default_rng(7).integers(-12, 13, (rows, cols, 3))).astype(np.uint8)


def in_a_frame(picture: np.ndarray, colour: tuple, widths: tuple) -> np.ndarray:
    """The picture inside a frame of one colour, `widths` px wide on the left, top, right and bottom."""
    left, top, right, bottom = widths
    rows, cols = picture.shape[:2]
    out = np.empty((rows + top + bottom, cols + left + right, 3), np.uint8)
    out[...] = colour
    out[top:top + rows, left:left + cols] = picture
    return out


def matted() -> np.ndarray:
    """The texture, 400 by 400, inside a mat of paper MAT px wide, the paper varying by 4 from pixel to pixel."""
    picture = in_a_frame(texture(400 - MAT[1] - MAT[3], 400 - MAT[0] - MAT[2]), PAPER, MAT).astype(np.int16)
    return (picture + np.random.default_rng(3).integers(-4, 5, picture.shape)).astype(np.uint8)


def matted_twice() -> np.ndarray:
    """The texture, 400 by 400, in a second mat inside the first, a thin dark line between them."""
    inner = in_a_frame(in_a_frame(texture(327, 323), PAPER, (20,) * 4), INK, (1,) * 4)
    return in_a_frame(inner, PAPER, MAT)


def under_an_even_sky() -> np.ndarray:
    """The texture, 400 by 400, under an even sky along the top; the ground is pale in the two lower corners only, nearly the sky's colour."""
    out = in_a_frame(texture(352, 400), SKY, (0, 48, 0, 0))
    out[-24:, :24] = out[-24:, -24:] = GROUND
    return out


class PostcardTest(StageTest):
    def test_one_square_and_one_performer_across_folds(self):
        store = foresight.Store(common.DATA / 'fold.json')
        tall, wide = dict(w=475, h=751), dict(w=1088, h=821)
        now = dict(kind='winter', light='night')
        store.worlds = [foresight.World('winter', 'old', foresight.shape(tall), time.time(), ['<cue/>'])]

        async def landscape(stream):
            stream.cues = ['<cue picture="Night over a bridge" side="left"></cue>']
            return True

        def paint(key, prompt, size, finish=None):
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

    def test_the_landscape_that_is_asked_for_comes_without_the_mat_of_paper(self):
        """1.2.22: the painter put a white mat round the picture; what the screen asks the painter for must be finished by cutting it away."""
        store = foresight.Store(common.DATA / 'mat.json')
        store.worlds = [foresight.World('winter', 'old', foresight.shape(dict(w=475, h=751)), time.time(), ['<cue/>'])]
        finishes = []

        async def landscape(stream):
            stream.cues = ['<cue picture="Dawn over a harbour" side="left"></cue>']
            return True

        def paint(key, prompt, size, finish=None):
            finishes.append(finish)
            (common.MATERIALS / key).write_bytes(b'landscape')

        async def show():
            with mock.patch.object(store, 'draw', landscape), mock.patch.object(foresight, 'moment', return_value=dict(kind='winter', light='night')), mock.patch.object(painter, 'paint', side_effect=paint):
                await foresight.ambient(dict(w=475, h=751), None, store, 'test')

        asyncio.run(show())
        self.assertEqual(len(finishes), 1)
        self.assertTrue(callable(finishes[0]), 'nobody has the last hand in the picture')
        self.assertEqual(postcard.mat(finishes[0](Image.fromarray(matted()))), (0, 0, 0, 0))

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

    def test_the_mat_of_paper_is_cut_away_on_every_side(self):
        picture = Image.fromarray(matted())
        self.assertLessEqual(max(abs(seen - width) for seen, width in zip(postcard.mat(picture), MAT)), 1)
        out = postcard.endless(picture)
        self.assertEqual(out.size, picture.size)
        self.assertEqual(postcard.mat(out), (0, 0, 0, 0))
        px = np.asarray(out).astype(int)
        rim = np.concatenate([px[0], px[-1], px[:, 0], px[:, -1]])
        self.assertGreater(np.abs(rim - PAPER).max(axis=1).min(), 100)  # not one pixel of the rim has a quarter of paper in it: the texture is more than 120 away

    def test_a_mat_with_one_corner_painted_over_is_still_found(self):
        picture = matted()
        picture[:30, :30] = INK
        self.assertEqual(postcard.mat(Image.fromarray(picture)), MAT)

    def test_an_even_sky_along_the_top_alone_is_no_mat(self):
        picture = Image.fromarray(under_an_even_sky())
        self.assertEqual(postcard.mat(picture), (0, 0, 0, 0))
        self.assertEqual(postcard.endless(picture).size, picture.size)
        along = under_an_even_sky()
        along[-24:] = GROUND  # the same corners, but pale all along the bottom
        self.assertEqual(postcard.mat(Image.fromarray(along)), (0, 48, 0, 24))

    def test_a_second_mat_inside_the_first_is_refused(self):
        picture = Image.fromarray(matted_twice())
        self.assertEqual(postcard.mat(picture), MAT)  # the outer one
        with self.assertRaises(ValueError):
            postcard.endless(picture)

    def test_the_finish_has_the_last_hand_and_a_refusal_leaves_no_file(self):
        kept, refused = 'pic-kept.webp', 'pic-refused.webp'
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(painter, 'PAINTED', Path(folder)):
            painted = {kept: matted(), refused: matted_twice()}

            def developed(key: str, limit: float) -> dict:
                name = f'{key}.png'
                Image.fromarray(painted[key]).save(Path(folder) / name)
                return {'out': {'images': [{'filename': name}]}}

            with mock.patch.object(painter, 'order', side_effect=list(painted)), mock.patch.object(painter, 'develop', side_effect=developed):
                painter.paint(kept, 'x', (400, 400), finish=postcard.endless)
                with Image.open(common.MATERIALS / kept) as out:
                    self.assertEqual(postcard.mat(out), (0, 0, 0, 0))
                with self.assertRaises(ValueError):
                    painter.paint(refused, 'x', (400, 400), finish=postcard.endless)
                self.assertFalse((common.MATERIALS / refused).exists())
                self.assertFalse((common.MATERIALS / f'{refused}.part').exists())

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
