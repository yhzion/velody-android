"""Writes app/src/main/assets/wake/keywords.txt: 하이 벨로디 in the tokens of the wake word model.

The model is kairess/ko-kws-zipformer-tiny on Hugging Face at revision c2430dd97501 (Apache License 2.0); its int8 files and
tokens.txt are in app/src/main/assets/wake. Its bpe.model is needed only here:

    uv run --with sentencepiece python tools/wake/keywords.py path/to/bpe.model
"""

import sys
from pathlib import Path

import sentencepiece

WAKE = Path(__file__).resolve().parents[2] / "app/src/main/assets/wake"

# What Korean speech blurs: the h, e/ae/yeo, o/eo and d/j. 하이 멜로디 and 나의 벨로디 are other words and stay out.
CALLS = ["하이 벨로디", "하이벨로디"] + [f"{hi} {vel}{lo}{di}" for hi in ("하이", "아이") for vel in ("벨", "밸", "별") for lo in ("로", "러") for di in ("디", "지")]

pieces = sentencepiece.SentencePieceProcessor(model_file=sys.argv[1])
known = {line.rsplit(" ", 1)[0] for line in (WAKE / "tokens.txt").read_text(encoding="utf-8").splitlines()}
lines = []
for call in dict.fromkeys(CALLS):
    tokens = pieces.encode(call, out_type=str)
    assert known.issuperset(tokens), (call, tokens)
    lines.append(" ".join(tokens) + " @" + call.replace(" ", "_") + "\n")
(WAKE / "keywords.txt").write_text("".join(lines), encoding="utf-8")
print(len(lines), "ways to say it")
