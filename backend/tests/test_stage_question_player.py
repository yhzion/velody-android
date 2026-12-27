import shutil
import subprocess
import unittest
from pathlib import Path


@unittest.skipUnless(shutil.which("node"), "needs node")
class PlayerQuestionTest(unittest.TestCase):
    def test_question_leaves_player_buttons_free(self):
        source = (Path(__file__).resolve().parents[1] / "stage/web/stage.js").read_text()
        functions = []
        for name in ("questionRoom", "questionPlace", "place", "controls"):
            start = source.index(f"function {name}(")
            functions.append(source[start : source.index("\n}", start) + 2])
        script = """
import assert from 'node:assert/strict';
const APP = true, question = {}, lesson = null, media = {}, playback = null;
const document = {body:{classList:{toggle(){}}}};
const refold = () => {}, showMore = () => {};
let innerWidth, innerHeight, placedHeight, top, hidden;
const box = {style:{}};
const byId = () => box;
const transport = {root:{hidden:true, querySelector:() => ({getBoundingClientRect:()=>({top})})},
                   update(){this.root.hidden = hidden}};
for (const [w,h] of [[475,751],[821,1088],[751,475],[1088,821],[320,640]]) {
  innerWidth=w; innerHeight=h;
  top=h-(w>h ? 90 : 168);
  for (const height of [96, 700]) {
    box.offsetHeight=height;
    hidden=true; place();
    const bottom=()=>parseFloat(box.style.top)+Math.min(height,parseFloat(box.style.maxHeight));
    const before=bottom();
    hidden=false; controls();
    assert.ok(bottom() <= top-8, `${w}x${h}: question ends at ${bottom()}, controls start at ${top}`);
    assert.ok(parseFloat(box.style.maxHeight)>=64);
    if(w<h) assert.ok(parseFloat(box.style.top)>=h*.46+w*.13);
    hidden=true; controls();
    assert.equal(bottom(),before);
    if(w<h) assert.equal(bottom(),h-120);
  }
}
"""
        run = subprocess.run(["node", "--input-type=module", "-"], input="\n".join(functions) + script, capture_output=True, text=True, timeout=10)
        self.assertEqual(run.returncode, 0, run.stderr)
