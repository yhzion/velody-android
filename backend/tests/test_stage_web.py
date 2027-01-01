"""The page of the stage is JavaScript that no test in Python runs: every module is at least parsed as what the page loads it as, an ES module, and what decides
the layout of the pills is run in node (``fit.js`` touches nothing of the page)."""

import json
import shutil
import subprocess
import unittest
from pathlib import Path

WEB = Path(__file__).resolve().parents[1] / "stage" / "web"
NODE = shutil.which("node")


class SyntaxTest(unittest.TestCase):
    @unittest.skipUnless(NODE, "node is not installed")
    def test_every_module_parses(self):
        """2026-12-25: a name declared twice in stage.js (``queue``, already that of the cues) kept the whole page from starting, and every test in Python was green."""
        for path in sorted(WEB.glob("*.js")):
            with self.subTest(path.name):
                done = subprocess.run([NODE, "--input-type=module", "--check", "-"], input=path.read_bytes(), capture_output=True, timeout=60)
                self.assertEqual(done.returncode, 0, done.stderr.decode(errors="replace")[-600:])


class ModelGestureTest(unittest.TestCase):
    @unittest.skipUnless(NODE, "node is not installed")
    def test_pinching_then_lifting_one_finger_keeps_the_view(self):
        script = """
import { Gestures } from './gestures.js';
import assert from 'node:assert/strict';
const g = new Gestures();
let resets = 0;
const v = {zoom:1, yaw:0, pitch:0, panX:0, panY:0, at:{x:150,y:100,s:100}, reset(){resets++}};
const event = (pointerId,clientX,clientY=100,timeStamp=10,type='pointerup')=>({pointerId,clientX,clientY,timeStamp,type});
g.down(v,event(1,150)); g.move(event(1,180,150));
assert.ok(v.yaw>0 && v.pitch>0);
const before = [v.yaw,v.pitch];
g.down(v,event(2,280,150)); g.move(event(2,380,150));
assert.deepEqual([v.zoom,v.panX,v.panY],[2,-30,-50]);
assert.deepEqual([v.yaw,v.pitch],before);
g.up(event(2,380,150)); assert.ok(v.held);
g.move(event(1,181,150)); assert.ok(v.yaw>before[0] && v.yaw-before[0]<0.01);
g.up(event(1,181,150)); assert.ok(v.keep && !v.held && v.zoom===2);
g.down(v,event(3,100)); g.down(v,event(4,300)); g.move(event(4,160));
g.up(event(4,160)); g.up(event(3,100)); assert.ok(Math.abs(v.zoom-0.6)<0.001);
assert.equal(resets,0);
g.down(v,event(5,100)); g.up(event(5,100,100,110,'pointercancel'));
g.down(v,event(6,100)); g.up(event(6,100,100,130)); assert.equal(resets,0);
g.down(v,event(7,100)); g.up(event(7,100,100,170)); assert.equal(resets,1);
g.down(v,event(8,100)); g.forget(v); assert.ok(!v.held && !g.move(event(8,130)));
"""
        done = subprocess.run([NODE, "--input-type=module", "-"], input=script, capture_output=True, text=True, cwd=WEB, timeout=10)
        self.assertEqual(done.returncode, 0, done.stderr[-600:])


class LayoutPlansTest(unittest.TestCase):
    @unittest.skipUnless(NODE, "node is not installed")
    def test_what_is_tried_first_and_what_only_at_the_end(self):
        """2026-12-25: one waiting pill alone lost its word "대기" on every screen, however wide. The layout that gives everything was left without a try in the open."""
        script = """
import assert from 'node:assert/strict';
import { plans } from './fit.js';
assert.deepEqual(plans(1, 1), [[1, 0, true], [1, 1, true], [1, 2, true], [1, 3, true], [1, 4, true], [1, 4, false]], 'one pill alone: in the open first, then giving step by step, and only at the very end a cut label');
assert.deepEqual(plans(3, 3), [[3, 0, true], [3, 1, true], [3, 2, true], [3, 3, true], [3, 4, true], [2, 4, true], [1, 4, true], [1, 4, false]],
                 'one of each kind is kept while the pills have something to give; only then does a kind go');
assert.deepEqual(plans(6, 3).slice(0, 7), [[6, 0, true], [5, 0, true], [4, 0, true], [3, 0, true], [3, 1, true], [3, 2, true], [3, 3, true]], 'as many as fit in the open come first');
assert.deepEqual(plans(2, 1), [[2, 0, true], [1, 0, true], [1, 1, true], [1, 2, true], [1, 3, true], [1, 4, true], [1, 4, false]], 'one kind only: a second of it goes before the first gives anything');
for (let all = 1; all <= 9; all += 1) for (let kinds = 1; kinds <= all; kinds += 1) {
  const tried = plans(all, kinds);
  assert.deepEqual(tried[0], [all, 0, true], 'the open row with everything comes first');
  assert.ok(tried.every(([n]) => n >= 1 && n <= all));
  assert.deepEqual(tried.filter(([, , whole]) => !whole), [[1, 4, false]], 'only the very last resort may cut a label');
}
"""
        done = subprocess.run([NODE, "--input-type=module", "-"], input=script, capture_output=True, text=True, cwd=WEB, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-600:])


class CornerTest(unittest.TestCase):
    """The top right corner holds the sign of the archive (#kept). Nothing else may be laid on it (#313)."""

    def run_node(self, script: str):
        done = subprocess.run([NODE, "--input-type=module", "-"], input=script, capture_output=True, text=True, cwd=WEB, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-600:])

    @unittest.skipUnless(NODE, "node is not installed")
    def test_the_pills_end_before_the_sign_of_the_archive(self):
        """In the app "송출" has moved to the settings and its sign is gone: the row ran to the edge of the screen, under the archive."""
        self.run_node("""
import assert from 'node:assert/strict';
const box = (left, width, top = 44, height = 40) => ({ left, right: left + width, top, bottom: top + height, width, height });
const boxes = {};
const element = (id) => ({ style: {}, hidden: id === 'question', append() {}, getBoundingClientRect: () => boxes[id] ?? box(0, 0, 0, 0) });
const elements = {};
globalThis.document = { getElementById: (id) => (elements[id] ??= element(id)), createElement: () => element(), body: { classList: { contains: () => false } } };
globalThis.ResizeObserver = class { observe() {} };
globalThis.addEventListener = () => {};
const { Queue } = await import('./queue.js');
for (const [W, H] of [[821, 1088], [751, 475]]) {
  Object.assign(globalThis, { innerWidth: W, innerHeight: H });
  Object.assign(boxes, { queue: box(150, W - 156, 40, 44), sign: box(6, 100), kept: box(W - 50, 44) });
  const queue = Object.assign(new Queue(), { pills: [{}], fit() {} });
  const end = () => W - parseInt(queue.row.style.right, 10);
  delete boxes.onair;
  queue.place();
  assert.ok(end() <= boxes.kept.left, `${W}x${H}: without "송출" the row ends at ${end()}, the archive begins at ${boxes.kept.left}`);
  boxes.onair = box(W - 150, 100);
  queue.place();
  assert.ok(end() <= boxes.onair.left, `${W}x${H}: the row ends at ${end()}, "송출" begins at ${boxes.onair.left}`);
}
""")

    @unittest.skipUnless(NODE, "node is not installed")
    def test_a_pill_that_can_be_pressed_is_a_button_and_says_what_it_does(self):
        """2026-12-27: "누르기 결정 6건" stood on his screen, and pressing it did nothing."""
        self.run_node("""
import assert from 'node:assert/strict';
class Element {
  constructor(tag) { Object.assign(this, { tag, style: {}, dataset: {}, children: [], heard: {}, classList: { toggle() {} } }); }
  append(...more) { this.children.push(...more); }
  replaceChildren(...now) { this.children = now; this.drawn = (this.drawn ?? 0) + 1; }
  setAttribute() {}
  addEventListener(kind, f) { this.heard[kind] = f; }
  getBoundingClientRect() { return { left: 0, right: 0, top: 0, bottom: 0, width: 0, height: 0 }; }
}
const elements = {};
globalThis.document = { getElementById: (id) => (elements[id] ??= new Element(id)), createElement: (tag) => new Element(tag), createElementNS: (ns, tag) => new Element(tag) };
globalThis.ResizeObserver = class { observe() {} };
globalThis.addEventListener = () => {};
const { Queue } = await import('./queue.js');
const jobs = [{ id: 'dev-inbox', t: 'Decisions: 6', s: 'ask', p: false, do: 'dev_list' }, { id: 'j1', t: '항공권', s: 'run', p: false }];
const sent = [];
const queue = Object.assign(new Queue({ send: (m) => sent.push(m) }), { place() {} });
queue.take(jobs);
const [inbox, job] = queue.pills;
assert.deepEqual([inbox.tag, job.tag], ['button', 'span']);
inbox.heard.click();
assert.deepEqual(sent, [{ type: 'support', do: 'dev_list', value: '0' }]);
queue.take([{ id: 'dev-work', t: 'App tasks: 6', s: 'run', p: false, do: 'dev_work' }]);
assert.equal(queue.pills[0].tag, 'button');
queue.pills[0].heard.click();
assert.deepEqual(sent.slice(1), [{ type: 'support', do: 'dev_work', value: '0' }]);
queue.take(jobs);
const draws = queue.row.drawn;
const words = (e) => (typeof e === 'string' ? e : (e.textContent ?? '') + e.children.map(words).join(''));
assert.equal(words(inbox), 'Decisions: 6', 'its own words say what it is for');
queue.take(structuredClone(jobs));
assert.equal(queue.row.drawn, draws, 'told the same again it draws nothing anew: a finger may lie on it');
const watched = Object.assign(new Queue(), { place() {} });
watched.take(jobs);
assert.equal(watched.pills[0].tag, 'span', 'on a big screen nobody can press it');
""")


class PlaylistTest(unittest.TestCase):
    """The rows of the playlist, drawn by player.js in node with the page faked: what he sees of each song."""

    @unittest.skipUnless(NODE, "node is not installed")
    def test_every_song_of_the_list_shows_its_cover_or_asks_the_stage_for_it(self):
        """2026-12-25: only a song that had been played had its album cover in the list; the others stood there without one."""
        done = subprocess.run([NODE, "--input-type=module", "-"], input="""
import assert from 'node:assert/strict';
class Element {
  constructor(tag) { Object.assign(this, { tag, dataset: {}, style: { setProperty() {} }, kids: {}, children: [], classList: { toggle() {} } }); }
  querySelector(q) { return (this.kids[q] ??= new Element(q)); }
  querySelectorAll() { return []; }
  get firstElementChild() { return (this.kids.first ??= new Element('first')); }
  get lastElementChild() { return (this.kids.last ??= new Element('last')); }
  replaceChildren(...now) { this.children = now; }
  before() {}
  cloneNode() { return new Element('copy'); }
  addEventListener() {}
  setAttribute() {}
  removeAttribute() {}
  focus() {}
}
globalThis.matchMedia = () => ({ matches: false });
globalThis.addEventListener = () => {};
globalThis.document = { createElement: (tag) => new Element(tag), activeElement: null };
const { Player } = await import('./player.js');
const player = new Player(new Element('root'), () => {});
const entries = [
  { key: 'a', id: 'vid0aaaaaaa', title: 'Super Shy', artist: 'NewJeans' },
  { key: 'b', id: 'vid0bbbbbbb', title: 'Hype Boy', artist: 'NewJeans' },
  { key: 'c', id: 'vid0ccccccc', title: 'Left & Right', artist: 'Seventeen' },
  { key: 'd', id: 'velody-episode', title: 'Podcast', artist: 'Velody' },
];
Object.assign(player, { entries, index: 0, current: null });
player.covers.set('vid0bbbbbbb', '/media/heard/0123456789ab-cover.webp');
player.render();
const shown = player.songs.children.map((row) => row.firstElementChild.querySelector('img').src);
assert.equal(shown[1], '/media/heard/0123456789ab-cover.webp', 'what is known is shown');
assert.equal(new URL(shown[0], 'http://stage').searchParams.get('title'), 'Super Shy', 'a song that has not been played asks for its cover');
assert.equal(new URL(shown[2], 'http://stage').pathname, '/cover');
assert.equal(new URL(shown[2], 'http://stage').searchParams.get('artist'), 'Seventeen');
assert.equal(shown[3], undefined, 'what the stage has no catalogue for is left without');
""", capture_output=True, text=True, cwd=WEB, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-600:])


class TopRowTest(unittest.TestCase):
    """How the row of the pills and a song share the top of the screen: the two functions of stage.js that decide it, run in node with the rest of the page faked."""

    @unittest.skipUnless(NODE, "node is not installed")
    def run_page(self, story: str):
        source = (WEB / "stage.js").read_text()
        measured = source[source.index("function measure() {"):]
        measured = measured[:measured.index("\n}\n") + 3]
        turned = source[source.index("function setPerforming(on) {"):]
        turned = turned[:turned.index("\n}\n") + 3]
        room = next(line for line in source.split("\n") if line.startswith("const roomOfLetters = "))
        fake = """
import assert from 'node:assert/strict';
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const HUD_H = 44;
const dock = { offsetHeight: 78 };
const classes = new Set();
const document = { body: { classList: { contains: (c) => classes.has(c), toggle(c, on) { if (on) classes.add(c); else classes.delete(c); } } } };
let pills = 0;
let rowBottom = 84;
const byId = () => ({ childElementCount: pills, getBoundingClientRect: () => ({ bottom: rowBottom }) });
const velodySvg = { setAttribute() {} };
let innerWidth = 475, innerHeight = 751;
let V = {};
const devicePixelRatio = 2;
"""
        done = subprocess.run([NODE, "--input-type=module", "-"], input=fake + measured + turned + room + "\nmeasure();\n" + story, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-700:])

    def test_the_row_takes_its_room_back_as_soon_as_no_song_runs(self):
        """2026-12-25: pills that came during a song were drawn over what came after the song, for the safe area was not measured again when the song stopped."""
        self.run_page("""
assert.equal(V.safe.y, HUD_H + 4, 'no pills: nothing is taken');
pills = 2;
measure();
assert.equal(V.safe.y, HUD_H + 4 + 44, 'pills: what is drawn begins under them');
setPerforming(true);
assert.equal(V.safe.y, HUD_H + 4, 'a song that runs is laid without their room');
setPerforming(true);
pills = 3;
measure();
assert.equal(V.safe.y, HUD_H + 4, 'pills that come during the song leave its layout alone');
rowBottom = 128;
setPerforming(false);
assert.equal(V.safe.y, 136, 'the cover row sits below the two controls');
setPerforming(false);
assert.equal(V.safe.y, 136, 'told twice, laid once');
rowBottom = 84;
setPerforming(true);
assert.equal(V.safe.y, HUD_H + 4, 'and again for the next song');
pills = 0;
measure();
setPerforming(false);
assert.equal(V.safe.y, HUD_H + 4, 'without pills nothing moves');
""")

    def test_new_letters_are_placed_by_the_safe_area_of_now(self):
        """2026-12-25: the letters kept the safe area they began with, so a line placed after the pills came could stand under them."""
        self.run_page("""
pills = 1;
measure();
const room = roomOfLetters();
assert.equal(room.safe, V.safe, 'the room of the letters is read when a line is placed');
assert.equal(room.safe.y, HUD_H + 4 + 44);
pills = 0;
measure();
assert.equal(room.safe, V.safe, 'and again after a change');
assert.equal(room.safe.y, HUD_H + 4);
""")


class AskButtonsTest(unittest.TestCase):
    """The buttons that offer what he may say next (``showAsk``), run in node with a dock of paper."""

    @unittest.skipUnless(NODE, "node is not installed")
    def standing(self, app: bool, width: int, keys: int) -> list[list[str]]:
        """What stands in the dock after ``keys`` buttons were offered: for each of them its classes."""
        source = (WEB / "stage.js").read_text()
        shown = source[source.index("function showAsk(key, ask) {"):]
        shown = shown[:shown.index("\n}\n") + 3]
        fake = f"""
const APP = {str(app).lower()};
const V = {{ w: {width} }};
const stood = [];
const dock = {{ append: (b) => stood.push(b), querySelectorAll: () => stood.filter((b) => !b.classList.contains('gone')) }};
const document = {{ createElement: () => {{
  const names = new Set();
  const b = {{ dataset: {{}}, classList: {{ add: (n) => names.add(n), contains: (n) => names.has(n), toggle: (n, on) => (on ? names.add(n) : names.delete(n)) }}, addEventListener() {{}} }};
  Object.defineProperty(b, 'className', {{ set: (v) => v.split(' ').forEach((n) => names.add(n)) }});
  b.names = names;
  return b;
}} }};
const requestAnimationFrame = (f) => f();
const tell = () => {{}}, open = () => {{}};
"""
        story = f"for (let n = 1; n <= {keys}; n += 1) showAsk('key' + n, 'say ' + n);\nconsole.log(JSON.stringify(stood.map((b) => [...b.names].sort())));"
        done = subprocess.run([NODE, "-e", fake + shown + story], capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr[-700:])
        return json.loads(done.stdout.strip().splitlines()[-1])

    def test_in_the_app_two_choices_stand_apart_beside_the_mode_switch(self):
        """2026-12-23: the buttons that offer his next words lay over the button of push to talk. In the app the first stands on one side and the second on the other, and no third."""
        self.assertEqual(self.standing(True, 475, 3), [["ask", "on"], ["ask", "on", "right"]])
        self.assertEqual(self.standing(True, 1000, 3), [["ask", "on"], ["ask", "on", "right"]], "a wide screen of the app is no wider than its mode switch")
        self.assertEqual(len(self.standing(False, 1000, 4)), 3, "the page on a big screen keeps its three")


if __name__ == "__main__":
    unittest.main()
