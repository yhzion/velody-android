"""Bounded geometric descriptions for spoken lessons. No generated code or asset URLs."""

import json
import re
from html import escape
from pathlib import Path

PROMPT = (Path(__file__).resolve().parents[1] / "native/velody-stage/src/lesson/assembly.txt").read_text(encoding="utf-8")
KINDS = {"box", "ball", "cylinder", "cone", "ring", "gear"}


def requested(ask: str, facts: dict) -> bool:
    words = "".join(ask.split()).lower()
    if facts.get("goods") or any(word in words for word in ("사진", "실물", "제품", "모델명", "가격", "수리")):
        return False
    return any(word in words for word in ("구조", "부품", "작동", "동력", "구동", "움직이", "움직여", "3d", "howdoes", "mechanism"))


def number(value: object, limit: int) -> bool:
    return isinstance(value, (float, int)) and not isinstance(value, bool) and abs(value) <= limit


def validate(raw: dict) -> dict[str, dict]:
    items, steps = raw.get("parts"), raw.get("steps")
    if not isinstance(items, list) or not 2 <= len(items) <= 8 or not isinstance(steps, list) or not 3 <= len(steps) <= 9:
        raise ValueError("invalid assembly size")
    parts: dict[str, dict] = {}
    count = 0
    for part in items:
        if not isinstance(part, dict) or part.keys() - {"id", "label", "pieces", "motion", "zoom", "pivot"}:
            raise ValueError("invalid assembly part")
        name, label, pieces = part.get("id"), part.get("label"), part.get("pieces")
        if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_]{1,24}", name) or name in parts:
            raise ValueError("invalid part id")
        if not isinstance(label, str) or not label.strip() or len(label) > 12 or any(c in label for c in "{}|<>"):
            raise ValueError("invalid part label")
        zoom, pivot = part.get("zoom", 1), part.get("pivot", [0, 0, 0])
        if not number(zoom, 2) or zoom < 1 or not isinstance(pivot, list) or len(pivot) != 3 or not all(number(n, 10) for n in pivot):
            raise ValueError("invalid part transform")
        if "motion" in part and (not isinstance(part["motion"], str) or not re.fullmatch(r"(spin|slide)[XYZ]", part["motion"])):
            raise ValueError("invalid motion")
        if not isinstance(pieces, list) or not pieces or count + len(pieces) > 64:
            raise ValueError("invalid piece count")
        count += len(pieces)
        for piece in pieces:
            if not isinstance(piece, list) or len(piece) != 10 or not isinstance(piece[0], str) or piece[0] not in KINDS:
                raise ValueError("unknown primitive")
            minimum = 0.01 if piece[0] in ("ring", "gear") else 0.001
            if not all(number(n, 10) for n in piece[1:7]) or min(piece[4:7]) < minimum or not all(number(n, 360) for n in piece[7:]):
                raise ValueError("invalid geometry")
        parts[name] = part
    mentioned = set()
    for step in steps:
        if not isinstance(step, dict) or set(step) != {"say"} or not isinstance(step["say"], str):
            raise ValueError("invalid assembly step")
        spoken = marked(step["say"], parts)
        mark = re.fullmatch(r"\{([A-Za-z0-9_]+)\|([^{}|]+)\}[^{}|]*", spoken)
        if not mark or mark[1] not in parts or mark[2] != parts[mark[1]]["label"]:
            raise ValueError("unknown spoken part")
        mentioned.add(mark[1])
    if mentioned != parts.keys():
        raise ValueError("unexplained parts")
    return parts


def marked(written: str, parts: dict[str, dict]) -> str:
    """An unmarked line may start with exactly one of the labels on this board."""
    if any(c in written for c in "{}|"):
        return written
    matches = [(name, part["label"]) for name, part in parts.items() if written.startswith(part["label"])]
    if len(matches) != 1:
        raise ValueError("missing or ambiguous part name")
    name, label = matches[0]
    return f"{{{name}|{label}}}{written[len(label):]}"


def figure(parts: dict[str, dict], size: tuple[int, int]) -> str:
    data = escape(json.dumps(list(parts.values()), ensure_ascii=False, separators=(",", ":")))
    labels = " · ".join(escape(p["label"]) for p in parts.values())
    return (
        f'<figure data-assembly="{data}" style="margin:0;width:{size[0]}px;height:{size[1]}px">'
        f'<svg viewBox="0 0 600 100"><text x="300" y="55" text-anchor="middle" fill="currentColor">{labels}</text></svg></figure>'
    )


def describe(raw: dict) -> list[str]:
    return ["3D schematic: " + json.dumps(raw["parts"], ensure_ascii=False), *(f"Step {i}. {step['say']}" for i, step in enumerate(raw["steps"], 1))]
