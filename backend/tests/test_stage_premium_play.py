"""A song goes on stage with the group that was approved for its recording, or she dances it alone; that is decided once. All made up from nothing."""
import json
import shutil
import subprocess
import threading
import unittest
from copy import deepcopy
from unittest import mock

import test_stage_editions as ledger
from test_stage_late_lyrics import SYNCED, WORDS, LateCase, Page, checked, settle, until
from test_stage_sandbox import STAGE

import editions
import performance


def pieces(got: list[dict]) -> list[dict]:
    return [m["value"] for m in got if m["type"] == "data" and m["key"].startswith("troupe")]


def told(got: list[dict], key: str) -> list[dict]:
    return [m["value"] for m in got if m["type"] == "data" and m["key"] == key]


def package(got: list[dict]) -> dict:
    return json.loads("".join(p["text"] for p in pieces(got)))


def played(page: Page) -> bool:
    return any(m["type"] == "play" for m in page.got)


class PremiumTest(LateCase):
    def setUp(self) -> None:
        super().setUp()
        self.book = ledger.LedgerTest()
        self.book.setUp()  # a ledger of its own, with a trio that does as it is told
        self.addCleanup(self.book.doCleanups)
        self.enterContext(mock.patch.object(performance, "PIECE", 1000))

    def song(self, **more) -> dict:
        return self.track(ledger.SONG, **{"duration_ms": ledger.TRACK["duration_ms"], "lyrics": checked(SYNCED), **more})

    def reviewed(self) -> tuple[dict, str]:
        """(package, digest of its review) that only lacks the operator's word."""
        editions.save(self.book.m)
        shown = self.book.rehearse()
        return shown[2], self.book.judge(*shown)["digest"]

    def revise(self) -> None:
        changed = deepcopy(self.book.m)
        changed["facts"] = []
        editions.save(changed)

    def alone(self, page: Page) -> None:
        self.assertTrue(played(page), "the song goes on without a group")
        self.assertEqual(pieces(page.got), [])
        self.assertTrue(told(page.got, "music"))
        self.assertFalse([m for m in told(page.got, "music") if m.keys() & {"troupe", "ensemble"}])

    def test_the_approved_group_comes_whole_before_the_song_and_only_once(self) -> None:
        shown, _ = self.book.staged()

        async def story(session, page):
            self.ear.free.clear()
            session.perform(self.song())
            await until(lambda: played(page))
            before = len(told(page.got, "music"))
            self.ear.free.set()
            await until(lambda: len(told(page.got, "music")) > before)  # it is measured better now
            await settle()
            self.assertGreater(len(told(page.got, "music")), before)
            self.assertEqual(package(page.got), shown[2])
            parts, songs = pieces(page.got), told(page.got, "music")
            self.assertGreater(len(parts), 1)
            self.assertEqual([p["n"] for p in parts], list(range(parts[0]["of"])))
            self.assertEqual({m["troupe"] for m in songs}, {p["mark"] for p in parts})
            keys = [m.get("key", "") for m in page.got]
            self.assertLess(max(i for i, key in enumerate(keys) if key.startswith("troupe")), keys.index("music"))
            rest = json.dumps([m for m in page.got if not m.get("key", "").startswith("troupe")])
            self.assertNotIn(shown[2]["members"][0]["table"][:200], rest)
            self.assertEqual(page.known(), WORDS)
        self.play(story)

    def test_without_an_approval_for_this_recording_she_dances_alone(self) -> None:
        shown, digest = self.reviewed()
        claims = {"ensemble": shown, "package": shown, "troupe": "abc", "approved": True, "digest": digest}
        cases = {"only reviewed": {}, "says so itself": claims}

        async def story(session, page):
            session.perform(self.song(**more))
            await until(lambda: played(page))
            await settle()
            self.alone(page)
        for name, more in cases.items():
            with self.subTest(name):
                self.play(story)
        editions.approve(ledger.SONG, ledger.STAGE, digest)
        for name, more in {"another length": {"duration_ms": 60_000}, "no length": {"duration_ms": 0}, "another edition": {"edition": "second"}}.items():
            with self.subTest(name):
                self.play(story)

    def test_an_approval_or_a_withdrawal_counts_from_the_next_play_on(self) -> None:
        shown, digest = self.reviewed()

        async def approved_late(session, page):
            session.perform(self.song(lyrics=[], lyrics_late=True))
            await until(lambda: played(page))
            editions.approve(ledger.SONG, ledger.STAGE, digest)
            performance.late_lyrics(self.song())
            await until(lambda: page.known() == WORDS)
            self.assertEqual(page.known(), WORDS)
            self.alone(page)
            page.got.clear()
            session.perform(self.song(anew=True))
            await until(lambda: played(page))
            self.assertEqual(package(page.got), shown)

        async def withdrawn(session, page):
            session.perform(self.song(lyrics=[], lyrics_late=True))
            await until(lambda: played(page))
            self.revise()
            performance.late_lyrics(self.song())
            await until(lambda: page.known() == WORDS)
            self.assertEqual({m.get("troupe") for m in told(page.got, "music")}, {pieces(page.got)[0]["mark"]}, "the group stays until the end")
            page.got.clear()
            session.perform(self.song(anew=True))
            await until(lambda: played(page))
            self.alone(page)
        self.play(approved_late)
        self.play(withdrawn)

    def test_what_was_withdrawn_after_the_song_was_prepared_is_not_played(self) -> None:
        self.book.staged()

        async def story(session, page):
            await performance.prepare(session.hello, self.song(), "test/model")
            prepared = performance._known[ledger.SONG]
            self.revise()
            session.perform(self.song())
            await until(lambda: played(page))
            self.assertIs(performance._known[ledger.SONG], prepared)
            self.alone(page)
        self.play(story)

    def slow(self) -> threading.Event:
        """The ledger answers only when this is set."""
        free, real = threading.Event(), editions.playable
        self.addCleanup(free.set)

        def playable(track):
            free.wait(5)
            return real(track)
        self.enterContext(mock.patch.object(editions, "playable", playable))
        return free

    def test_a_song_that_is_stopped_while_its_group_is_fetched_leaves_nothing(self) -> None:
        self.book.staged()
        free = self.slow()

        async def story(session, page):
            session.perform(self.song())
            await settle()
            await session.clear()
            free.set()
            await settle()
            self.assertFalse(played(page))
            self.assertEqual((pieces(page.got), told(page.got, "music"), performance._known), ([], [], {}))
        self.play(story)

    def test_what_is_known_of_her_dance_while_the_group_is_fetched_still_reaches_the_page(self) -> None:
        free = self.slow()

        async def story(session, page):
            session.perform(self.song())
            await until(lambda: ledger.SONG in performance._known and performance._known[ledger.SONG].heard.is_set())
            await performance._known[ledger.SONG]._tell_dance()
            self.assertNotIn("dance", [m["type"] for m in page.got])
            free.set()
            await until(lambda: played(page))
            self.assertIn("dance", [m["type"] for m in page.got])
        self.play(story)

    def test_a_page_that_comes_back_and_a_big_screen_get_the_group_before_the_song(self) -> None:
        shown, _ = self.book.staged()

        async def story(session, page):
            session.perform(self.song())
            await until(lambda: played(page))
            await settle()
            again = Page()
            session.pages, session.on_air = [again], True
            await session.arrive(again, {**session.hello, "have": {}})
            for got in (again.got, session.snapshot()):
                keys = [m.get("key", "") for m in got]
                self.assertEqual(package(got), shown[2])
                self.assertLess(max(i for i, key in enumerate(keys) if key.startswith("troupe")), keys.index("music"))
                self.assertEqual(told(got, "music")[0]["troupe"], pieces(got)[0]["mark"])
        self.play(story)


class PageTest(unittest.TestCase):
    """What stage.js makes of these messages, run in node with the rest of the page faked."""

    HARNESS = """
import assert from 'node:assert/strict';
const none = () => {};
const WATCH = false, APP = true, MIDDLE = 1, transport = null, letters = null, patterns = {};
const media = { audio: null, data: null }, cues = new Map(), queue = [], pace = { start: none };
const base = { wardrobe: { begin: none }, place: none };
const [account, controls, yieldAll, rehearse, choreograph, tune, settleIn, mood] = Array(8).fill(none);
const middle = () => [0, 0], carry = () => { media.data = null; };
let inSpace = false, screenId = null, able = true;
const seen = []; // the group that the take was given, each time
const take = { able: true, score: null, play(music) { seen.push(music.ensemble); this.score = music.ensemble && able ? {} : null; } };
"""
    STORY = """
const send = (key, value) => takeIn({ type: 'data', key, value });
const bring = (mark, group, but) => {
  const text = JSON.stringify(group), of = 3, long = Math.ceil(text.length / of);
  for (let n = 0; n < of; n++) if (n !== but) send(`troupe ${n}`, { mark, n, of, text: text.slice(n * long, (n + 1) * long) });
};
const song = (troupe, more) => send('music', { id: 'test', beats: {}, ...(troupe && { troupe }), ...more });
const anew = (id) => { takeIn({ type: 'moment', id }); seen.length = 0; };
const trio = { version: 1, members: ['a', 'b', 'c'] };
"""

    @unittest.skipUnless(shutil.which("node"), "needs node")
    def run_page(self, story: str) -> None:
        source = (STAGE / "web/stage.js").read_text()

        def cut(start: str, end: str) -> str:
            text = source[source.index(start):]
            return text[:text.index(end) + len(end)]
        page = cut("let parcel = null;", "  settleIn();\n}\n") + cut("function takeIn(msg) {", "\n}\n")
        done = subprocess.run(["node", "--input-type=module", "-"], input=self.HARNESS + page + self.STORY + story, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-900:])

    def test_the_group_dances_from_the_first_to_the_last_measurement_and_through_a_break_of_the_line(self) -> None:
        self.run_page("""
bring('m1', trio);
song('m1');
const first = seen[0];
assert.deepEqual(first, trio);
song('m1', { tempo: 100 });
assert.equal(seen[1], first, 'better measurements bring the very same one');
assert.equal(media.data.tempo, 100);
bring('m1', trio);
assert.equal(parcel, null, 'what comes again is not kept twice');
song('m1');
assert.equal(seen[2], first);
""")

    def test_nobody_joins_her_in_the_middle_of_a_song(self) -> None:
        self.run_page("""
song();
bring('m1', trio);
song();
assert.deepEqual(seen, [undefined, undefined], 'the song names no group');
anew(2);
bring('m3', trio, 1);
song('m3');
bring('m3', trio);
song('m3');
assert.deepEqual(seen, [undefined, undefined], 'a piece was missing when it began');
anew(3);
bring('m1', trio);
song('m2');
assert.deepEqual(seen, [undefined], 'it names another');
""")

    def test_the_next_play_has_a_group_of_its_own_or_none(self) -> None:
        self.run_page("""
bring('m1', trio);
song('m1');
anew(2);
song();
assert.deepEqual(seen, [undefined]);
anew(3);
bring('m1', trio);
song('m1');
song(); // the page was away when the same song was put on again, without the group
assert.deepEqual(seen, [trio, undefined]);
""")

    def test_bad_parcels_and_inline_groups_leave_the_song_playable_alone(self) -> None:
        self.run_page("""
for (const piece of [null, {n: 0, of: -2, text: '{}'}, {n: 0, of: 1, text: '{'}, {n: 1, of: 1, text: '{}'}]) {
  anew(2);
  send('troupe 0', piece && {mark: 'm', ...piece});
  song('m', {ensemble: trio});
  song('m', {ensemble: trio, tempo: 110});
  assert.deepEqual(seen, [undefined, undefined]);
  assert.equal(media.data.tempo, 110);
}
bring('x', trio);
anew(3);
song('x');
assert.deepEqual(seen, [undefined]);
""")

    def test_a_group_that_cannot_be_danced_is_read_once(self) -> None:
        self.run_page("""
able = false;
bring('m1', trio);
song('m1');
song('m1', { tempo: 100 });
assert.deepEqual(seen, [trio, undefined]);
assert.equal(media.data.tempo, 100);
""")


if __name__ == "__main__":
    unittest.main()
