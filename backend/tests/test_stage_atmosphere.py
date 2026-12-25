import shutil
import subprocess
import unittest
from pathlib import Path

from test_stage_space import PARTS, dressed

import atmosphere
import song_space


class AtmosphereTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which('node'), 'needs node')
    def test_drops_travel_at_the_directed_velocity_even_during_a_gust(self):
        test = Path(__file__).resolve().parents[2] / 'tools/stage/weathertest.mjs'
        subprocess.run(['node', '--no-warnings', test], check=True, timeout=15)

    def test_wind_changes_direction_and_character_with_the_song(self):
        def storm(line):
            scene = dressed('MOVE: orbit\nWEATHER: ' + line, place='street', mood='dusk')
            return song_space.chain([], [(PARTS[0], {'told': 'the storm', 'link': None, 'thing': ''}, scene)])[0]

        a = storm('rain threads left 42 reveal 65%')
        b = storm('rain sheets right 90 sweep 30')
        self.assertEqual(a['atmosphere'], dict(kind='rain', shape='threads', heading=-90, force=.42, intent='reveal', peak=.65))
        self.assertEqual(b['atmosphere'], dict(kind='rain', shape='sheets', heading=90, force=.9, intent='sweep', peak=.3))
        self.assertGreater(b['ground']['wet'], a['ground']['wet'])
        self.assertEqual((a['air'], a['move']), ('rain', 'orbit'))

    def test_indoor_or_inapplicable_and_malformed_directions(self):
        for request in ('rain threads left 65 build 40', 'snow powder cross 80 sweep 50', 'sun shafts right 70 linger 20'):
            theatre = dressed('WEATHER: ' + request, place='theatre', mood='noon')
            self.assertNotIn('atmosphere', theatre)
            self.assertEqual(theatre['air'], 'dust')
        self.assertNotIn('atmosphere', dressed('WEATHER: sun shafts right 70 linger 20', place='shore', mood='moon'))
        self.assertIsNone(atmosphere.read('wind threads left 30 build 50'))
        self.assertIsNone(atmosphere.read('rain mist right NaN sweep 50'))
        self.assertEqual(dressed('WEATHER: still', place='forest', mood='storm')['air'], 'none')

    def test_a_snowfield_stays_snow_even_if_the_writer_asks_for_the_cabin_wood(self):
        scene = dressed('WEATHER: snow flakes towards 50 build 45\nTEXTURE floor: oak-grain', place='snow', mood='moon')
        made = song_space.chain([], [(PARTS[0], {'told': 'frost', 'link': None, 'thing': ''}, scene)])[0]
        self.assertNotIn('tile', made['matters']['floor'])
        self.assertEqual(made['matters']['floor']['kind'], 'snow')

    def test_snow_and_blossoms_follow_the_director_and_daylight_changes_the_light(self):
        winter = dressed('WEATHER: snow powder away 55 linger 30', place='forest', mood='dawn')
        spring = dressed('WEATHER: wind petals left 65 sweep 55', place='forest', mood='dawn')
        beam = dressed('WEATHER: sun honey left 75 reveal 50', place='forest', mood='dawn')
        grey = dressed('WEATHER: cloud banks towards 60 build 50', place='forest', mood='dawn')
        self.assertEqual((winter['air'], spring['air']), ('snow', 'petals'))
        self.assertGreater(beam['light']['strong'], grey['light']['strong'])
        self.assertGreater(grey['sky']['clouds'], beam['sky']['clouds'])
        self.assertEqual((beam['sky']['disc'], grey['sky']['disc']), (True, False))
        self.assertEqual(atmosphere.theme('첫눈', 20, .92)['shape'], 'flurry')
        self.assertEqual(atmosphere.theme('비가 오는 거리', 30, .1)['shape'], 'mist')
        self.assertIsNone(atmosphere.theme('bright train window', 80, .5))
