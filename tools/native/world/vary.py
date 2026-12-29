"""Cases that vary on their own: each answer of a recorded case made late, silent, cut, torn down, empty, not JSON, of another status,
too large, of a wrong length, in pieces, and its JSON with fields missing or of a wrong type."""

import copy
import json
import random

HOWS = {
    "late": {"how": "late", "after": 1.0},
    "silent": {"how": "silent"},
    "cut": {"how": "cut"},
    "reset": {"how": "reset"},
    "reset-body": {"how": "reset_body"},
    "longer": {"how": "longer"},
    "shorter": {"how": "shorter"},
    "pieces": {"how": "pieces"},
    "empty": {"text": ""},
    "not-json": {"text": "<html>busy</html>"},
    "bom": {"bom": True},
    "404": {"status": 404},
    "429": {"status": 429, "headers": {"Retry-After": "1"}},
    "500": {"status": 500},
    "302-nowhere": {"status": 302},
    "302": {"status": 302, "headers": {"Location": "/moved"}},
    "large": {"size": 3_000_000},
}
BODY = ("json", "text", "b64", "size", "parts")
WRONG = [None, "x", "7", "", 0, 7, 2.5, True, [], {}, [None], -1, 1e12]  # beyond 2^63 Python keeps every digit and Rust does not


def paths(value, at=()):
    if isinstance(value, dict):
        for key, one in value.items():
            yield (*at, key)
            yield from paths(one, (*at, key))
    elif isinstance(value, list):
        for index, one in list(enumerate(value))[:3]:
            yield (*at, index)
            yield from paths(one, (*at, index))


def changed(body, path, value):
    """``body`` with the place at ``path`` set to ``value``, or taken out when ``value`` is Ellipsis."""
    body = copy.deepcopy(body)
    holder = body
    for step in path[:-1]:
        holder = holder[step]
    if value is ...:
        del holder[path[-1]]
    else:
        holder[path[-1]] = value
    return body


def variants(case, per_answer):
    """The varied cases made from ``case``, the same on every run."""
    if case.get("vary") is False:
        return
    chance = random.Random(case["name"])
    for index, entry in enumerate(case.get("answers", [])):

        def made(label, new):
            answers = list(case["answers"])
            answers[index] = new
            if new.get("status") == 302 and "Location" in new.get("headers", {}):
                answers.append(
                    {
                        **{
                            k: v
                            for k, v in entry.items()
                            if k not in ("path", "query", "times", "body_has", "method")
                        },
                        "path": "/moved",
                    }
                )
            return {
                **case,
                "name": f"{case['name']}#{index}:{label}",
                "answers": answers,
            }

        for label, extra in HOWS.items():
            new = {**entry, **extra}
            if "text" in extra or "size" in extra or label in ("silent", "reset"):  # where nothing of the body is sent
                new = {**{k: v for k, v in entry.items() if k not in BODY}, **extra}
            if extra.get("bom"):
                del new["bom"]
                if "json" not in new:
                    continue
                new["text"] = "\ufeff" + json.dumps(new.pop("json"), ensure_ascii=False)
            yield made(label, new)
        if "json" not in entry:
            continue
        body = entry["json"]
        every = [(path, value) for path in paths(body) for value in [..., *WRONG]]
        chance.shuffle(every)
        # Every place once taken out and once of another type, then what is left of the budget at random.
        first, seen = [], set()
        for path, value in every:
            mark = (
                tuple(0 if isinstance(step, int) else step for step in path),
                value is ...,
            )
            if mark not in seen:
                seen.add(mark)
                first.append((path, value))
        rest = [one for one in every if one not in first]
        for number, (path, value) in enumerate((first + rest)[:per_answer]):
            yield made(
                f"json{number}:{'.'.join(map(str, path))}={'gone' if value is ... else json.dumps(value)}",
                {**entry, "json": changed(body, path, value)},
            )
        for label, value in [
            ("whole-list", []),
            ("whole-object", {}),
            ("whole-null", None),
            ("whole-text", "no"),
        ]:
            yield made(label, {**entry, "json": value})
