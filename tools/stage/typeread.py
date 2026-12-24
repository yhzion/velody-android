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


def in_rows(seen) -> str:
    """What was read, row by row and from left to right: the reader itself goes by upper edges, and the key word of a line is the larger one."""
    rows: list[list] = []
    for text, box in sorted(zip(seen["rec_texts"], seen["rec_boxes"].tolist()), key=lambda s: -(s[1][3] - s[1][1])):  # the large ones make the rows
        middle = (box[1] + box[3]) / 2
        row = next((r for r in rows if r[0][1][1] < middle < r[0][1][3]), None)
        row.append((text, box)) if row else rows.append([(text, box)])
    return "".join(text for row in sorted(rows, key=lambda r: r[0][1][1] + r[0][1][3]) for text, _ in sorted(row, key=lambda s: s[1][0]))


found = []
for l in lines:
    read = in_rows(eye.predict(str(folder / f"{l['n']}.jpg"))[0])
    want, got = tight(l["text"]), tight(read)
    share = sum(b.size for b in SequenceMatcher(None, want, got, autojunk=False).get_matching_blocks()) / max(1, len(want))
    found.append(share)
    print(f"{share:4.0%}  {l['text']}  <-  {read}")
print(f"{len(found)} lines, letters read: {sum(found) / len(found):.0%} on average; lines read by at least 80 %: {sum(f >= 0.8 for f in found)}")
