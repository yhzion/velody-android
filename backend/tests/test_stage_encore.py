import json
import shutil
import subprocess
import unittest
from pathlib import Path

from test_stage_space import JOURNEY, NIGHT, PARTS, dressed

import song_space


class EncoreTest(unittest.TestCase):
    def test_one_direction_survives_both_writers(self):
        data = song_space.read_journey(JOURNEY.replace('into drum', 'into drum | STUNT pixel 65%') + ' | STUNT reef 30', PARTS)
        plans = song_space._from_journey(data, PARTS, {}, [NIGHT, NIGHT], bytes(20))
        self.assertEqual([('pixel', .65), ('reef', .3)], [(p['stunt'], p['accent']) for p in plans])
        self.assertEqual('into', data['scenes'][0]['link'])
        self.assertNotIn('stunt', song_space.read_scene('STUNT: zoom 70'))
        self.assertNotIn('stunt', song_space.read_scene('STUNT: fall 0.5 then flight'))
        self.assertEqual(.75, song_space.read_scene('STUNT: flight 99')['accent'])

    def test_reef_has_its_own_ecology_instead_of_surface_weather(self):
        scene = dressed('STUNT: reef 55\nWEATHER: rain threads left 75 build 50')
        self.assertEqual(('reef', 'bubbles', 'sand'), (scene['place'], scene['air'], scene['matters']['floor']['kind']))
        self.assertIn('sea-fan', scene['forms'])
        self.assertNotIn('atmosphere', scene)
        self.assertEqual('sky', dressed('STUNT: fall 70', place='theatre')['place'])

    def test_unwritten_song_takes_the_image_of_the_phrase_not_a_rotation(self):
        for word, wanted in [('픽셀', 'pixel'), ('자유 낙하', 'fall'), ('날아오른다', 'flight'), ('산호', 'reef')]:
            journey, plans = song_space.by_rule({'title': 'A', 'artist': 'B'}, PARTS, {}, 'pop', {0: word, 3: word})
            out = song_space.chain([], list(zip(PARTS, journey['scenes'], plans)))
            self.assertEqual(wanted, out[0]['stunt'])
            self.assertNotIn('stunt', out[1])
        self.assertFalse(song_space._moment('a quiet room', 'room', .5))

    def test_a_prop_to_jump_is_not_enlarged_into_a_wall(self):
        scene = dressed('SET: suitcase cross x0.3; dice left every 10 distance 5')
        bag = next(q for q in scene['set'] if q['form'] == 'suitcase')
        self.assertEqual(('cross', 0.3), (bag['how'], bag['size']))
        self.assertLess(max(p['y'] + p['h'] for p in scene['forms']['suitcase']) * bag['size'], 0.42)
        self.assertFalse(song_space._moment('fall in love', 'street', 0.8))

    @unittest.skipUnless(shutil.which('node'), 'needs node')
    def test_camera_and_actor_preserve_the_marks(self):
        script = Path(__file__).resolve().parents[2] / 'tools/stage/encoretest.mjs'
        setups = {'over': 'SET: suitcase cross x0.3', 'round': 'SET: mailbox cross x0.68', 'clear': 'STUNT: still',
                  'pixel': 'STUNT: pixel 50', 'flight': 'STUNT: flight 50', 'fall': 'STUNT: fall 50', 'reef': 'STUNT: reef 50'}
        scenes = {}
        for name, text in setups.items():
            scene = dressed('MOVE: glide\nHERO: clock\nWORDS: stand hang\n' + text, place='street', mood='dawn')
            scenes[name] = song_space.chain([], [(PARTS[0], {'link': None, 'thing': '', 'told': ''}, scene)])[0]
        subprocess.run(['node', '--no-warnings', script, '--scenes'], input=json.dumps(scenes), text=True, check=True, timeout=15)
