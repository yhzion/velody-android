"""Lets a real model choose the cards of conversation support for invented talk, and counts what it misses and what it lays down for nothing.

    python3 backend/tests/real_support.py [model ...] [--part tune|score|song] [--rounds 2] [--long] [--show]

The talk is in ``support_talk.json``: "tune" is for working on the instruction (``support.LOOK``), "score" only for the last count, "song" is what is sung there. Whoever looks at what went wrong in "score" and
changes the instruction for it has to write new talk for it. The way is the one of the gateway: what the model gets to see is written by ``Support._view``, and nobody stands in for it.
``--long`` is the middle of an occasion: three other cases have been said before, and their cards have been shown. Nothing of them may come again.
Not part of the suite: it needs the models.
"""

import argparse
import json
import re
import statistics
import sys
import time
from collections import Counter, deque
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_choice
import phrases
import support

TALK = Path(__file__).with_name("support_talk.json")
LIKE = {"term": {"thing", "answer"}, "thing": {"term", "person", "answer"}, "person": {"thing", "answer"}, "answer": {"number", "term", "thing", "person"}, "number": {"answer"}, "point": set(), "song": set()}  # shown as the other it helps as well


def view(case: dict, earlier: list[dict] = ()) -> str:
    """What the model gets to see of ``case``, after the cases ``earlier``."""
    lines = [(0.0, "said", line) for line in (*(line for one in earlier for line in (*one["before"], *one["new"])), *case["before"], *case["new"])]
    shown = {phrases.normalize(one["about"]): 0.0 for one in earlier if one["want"]}
    seat = SimpleNamespace(_lines=deque(lines), sounds={}, now=lambda: 0.0, _shown=shown, hint="", situation=case["situation"], store=SimpleNamespace(outcomes=lambda since: {}),
                           session=SimpleNamespace(deps=SimpleNamespace(memory=None), music_playing=False))
    return support.Support._view(seat, case["new"])


def bare(text: str) -> str:
    return re.sub(r"[^0-9a-z가-힣]", "", text.lower())


def about_it(card: dict, case: dict) -> bool:
    """Whether the card is about the thing that was meant, however it is spelled."""
    told = bare(" ".join(str(card.get(key) or "") for key in ("term", "title", "text", "ask", "query", "wiki")))
    return any(name in told for name in map(bare, (case["about"], *case["also"])) if len(name) > 1)


def judged(model: str, case: dict, earlier: list[dict] = ()) -> tuple[str, dict | None, float]:
    """("right", "other kind", "other thing", "missed", "false", "none", "broken"), the card, the seconds."""
    began = time.monotonic()
    try:
        answer = support.parsed(model_choice.ask(model, [{"role": "system", "content": support.LOOK}, {"role": "user", "content": view(case, earlier)}], support.LOOK_TOKENS, model_choice.ROLES["support"].effort, support.WITHIN_S))
    except (OSError, ValueError):
        return "broken", None, time.monotonic() - began
    took, card = time.monotonic() - began, answer.get("card")
    if not answer:
        return "broken", None, took
    if not isinstance(card, dict):
        return "missed" if case["want"] else "none", None, took
    if not case["want"]:
        return "false", card, took
    if case["want"] not in ("point", "song") and not about_it(card, case):
        return "other thing", card, took
    kind = card.get("kind")
    return "right" if kind == case["want"] or kind in LIKE[case["want"]] else "other kind", card, took


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("models", nargs="*", default=[model_choice.chosen("support")])
    parser.add_argument("--part", choices=("tune", "score", "song"), default="tune")
    parser.add_argument("--rounds", type=int, default=2)
    parser.add_argument("--long", action="store_true", help="in the middle of an occasion")
    parser.add_argument("--show", action="store_true", help="what went wrong")
    asked = parser.parse_args()
    cases = [case for case in json.loads(TALK.read_text(encoding="utf-8")) if case["part"] == asked.part]
    talk = [case for case in cases if case["want"]]
    earlier = {id(case): [one for n in (3, 11, 23) if (one := talk[(at + n) % len(talk)]) is not case] if asked.long else [] for at, case in enumerate(cases)}
    for model in asked.models:
        with ThreadPoolExecutor(8) as pool:
            found = list(pool.map(lambda case: (case, *judged(model, case, earlier[id(case)])), cases * asked.rounds))
        want, none = ([f for f in found if bool(f[0]["want"]) == wanted] for wanted in (True, False))
        how, seconds = Counter(f[1] for f in found), sorted(f[3] for f in found)
        print(f"{model} on {asked.part}{' in the middle' if asked.long else ''}: of {len(want)} wanted {how['right']} right, {how['missed']} missed, {how['other thing']} about something else, {how['other kind']} of another kind; "
              f"of {len(none)} not wanted {how['false']} false; {how['broken']} broken; median {statistics.median(seconds):.2f} s, p90 {seconds[int(len(seconds) * 0.9)]:.2f} s")
        print("   missed by kind:", dict(Counter(f[0]["want"] for f in want if f[1] == "missed")), "of", dict(Counter(f[0]["want"] for f in want)))
        if asked.show:
            for case, what, card, _ in sorted(found, key=lambda f: f[1]):
                if what not in ("right", "none"):
                    print(f"   {what:11} [{case['want'] or '-'}: {case['about']}] {' / '.join(case['new'])[:110]} -> {card and (card.get('kind'), card.get('term') or card.get('title'))}")


if __name__ == "__main__":
    main()
