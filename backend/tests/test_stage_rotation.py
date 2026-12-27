import shutil
import subprocess
import unittest
from pathlib import Path


STAGE = Path(__file__).resolve().parents[1] / "stage" / "web" / "stage.js"
NODE = shutil.which("node")


@unittest.skipUnless(NODE, "node is not installed")
class RotationTest(unittest.TestCase):
    def run_stage(self, method, script):
        source = STAGE.read_text()
        start = source.index(method)
        indent = source[source.rindex("\n", 0, start) + 1 : start]
        end = source.index("\n" + indent + "}\n", start) + len(indent) + 2
        function = source[start:end]
        if indent:
            function = "function " + function
        result = subprocess.run([NODE, "--input-type=module", "-"], input=("import assert from 'node:assert/strict';\n" + function + "\n" + script), text=True, capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_full_photo_does_not_use_fixed_size_text_fit(self):
        self.run_stage(
            "layout() {",
            """
const HALVES = {};
let place = 'full';
const box = () => place === 'full' ? {x:0,y:0,w:751,h:475,full:true} : {x:10,y:10,w:200,h:150};
const classes = new Set();
const cue = { backdrop:true, align:['center','center'], body:{style:{zoom:'0.63'}},
  root:{style:{}, classList:{toggle(name,on){on ? classes.add(name) : classes.delete(name);}}},
  fill(b) { this.root.style.width = `${b.w}px`; this.body.style.zoom = '0.63'; }, clear() {} };
layout.call(cue);
assert.deepEqual([cue.root.style.width, cue.root.style.height, cue.body.style.zoom, classes.has('v-world')], ['100%','100%','',true]);
place = 'partial';
layout.call(cue);
assert.deepEqual([cue.root.style.width, cue.body.style.zoom, classes.has('v-world')], ['200px','0.63',false]);
""",
        )

    def test_rotation_checks_occupied_places_after_layout(self):
        self.run_stage(
            "function refold() {",
            """
let V = {w:475,h:751,safe:{}};
const measure = () => { V={w:751,h:475,safe:{}}; };
const letters = null, take = null, inSpace = false, video = null;
const queue = [], pending = new Map();
const base = {pos:{x:200,y:500,r:22},placeExpr:'0.4 0.7 0.2 0.2'};
const velodies = new Map([['velody', base]]);
const events = [];
const cues = new Map([['world',{box:{full:true},backdrop:true,layout(){events.push('background laid out');}}],
  ['title',{box:{x:0,y:0},root:{style:{}}}]]);
const reshape = () => events.push('foreground laid out');
const resting = () => false, greet = () => {};
const seat = () => events.push('used old placement preference without checking');
const giveWay = () => events.push('checked occupied places');
refold();
assert.deepEqual(events,['background laid out','foreground laid out','checked occupied places']);
""",
        )
