"""Reads the frames of `takesheet.mjs <recording> - lines --keep <folder>` by machine and tells how much of every line it found.
  ~/.venvs/paddle-ocr/bin/python tools/stage/typeread.py <folder of shots>"""
import json
import re
import sys
from difflib import SequenceMatcher
from pathlib import Path

from paddleocr import PaddleOCR

folder = Path(sys.argv[1])
lines = json.loads((folder / "lines.json").read_text())
eye = PaddleOCR(lang="korean" if any(re.search("[가-힣]", l["text"]) for l in lines) else "en", device="cpu", enable_mkldnn=False,
                use_doc_orientation_classify=False, use_doc_unwarping=False, use_textline_orientation=False)


def tight(text: str) -> str:
    return re.sub(r"[\W_]", "", text.lower())


found = []
for l in lines:
    read = "".join(eye.predict(str(folder / f"{l['n']}.jpg"))[0]["rec_texts"])
    want, got = tight(l["text"]), tight(read)
    share = sum(b.size for b in SequenceMatcher(None, want, got, autojunk=False).get_matching_blocks()) / max(1, len(want))
    found.append(share)
    print(f"{share:4.0%}  {l['text']}  <-  {read}")
print(f"{len(found)} lines, letters read: {sum(found) / len(found):.0%} on average; lines read by at least 80 %: {sum(f >= 0.8 for f in found)}")
