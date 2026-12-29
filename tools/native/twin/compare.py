"""Two records of one scene, made comparable and compared.

Always made equal: ids and the stage's counters (by order of first appearance), the run's own folders, times of the made-up clock
(five-minute steps since the run began) and the seconds of a date. Everything else that differs between two runs of the same
server stands in ``noise.json``, each entry with its reason; nothing else is ignored.

    {"at": "outside\\.probe", "do": "sort", "of": "regex", "to": "text", "reason": "..."}

``at`` is matched against the whole path to a value (keys joined by dots, ``[]`` for any index). ``do``:
``sort``    the order of that list says nothing
``once``    of equal entries of that list one is kept
``first``   the first entry of that list alone is kept
``apart``   the entries in which ``of`` is found are told after the others, in their own order: they come from a task of their own
``drop``    the value is left out
``round``   a number there is told to the nearest whole one
``rename``  ``of`` in a key of that object becomes ``to``
``sub``     ``of`` in a text there becomes ``to``
"""

import json
import re
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from typing import Any

NOISE = json.loads((Path(__file__).resolve().parent / "noise.json").read_text())
ID = re.compile(r"\b(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{32}|[0-9a-f]{12})\b")
DATE = re.compile(r"(\d{4}-\d\d-\d\d[T ]\d\d:\d\d):\d\d(?:[.,]\d+)?")
COUNTERS = ("id", "seq")  # a number under these names is a counter though it looks like a time
COUNT = re.compile(r"(?<!\d)\d{10}(?!\d)")
STEP_S = 300  # a time of the made-up clock is told by the five minutes it fell in
RECORDINGS = Path(".local/share/velody/stage/recordings")
MAX_RECORDING = 8 * 1024 * 1024
NOT_COMPARED = ("took", "tail", "began", "not_yet", "folders")
# A step may take this much longer on one side: the machine's own unevenness, not a wait of the server.
SLACK_S, SLACK_SHARE = 1.5, 0.35

for _rule in NOISE:
    if not _rule.get("reason", "").strip():
        raise ValueError(f"noise.json: an entry without a reason: {_rule}")


def canonical(value) -> str:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, default=repr)


def short(value) -> str:
    text = canonical(value)
    return text if len(text) <= 240 else text[:240] + "..."


def recorded_files(home: Path, files: dict) -> dict:
    """Compare complete stage messages. Cutting a prefix before removing elapsed times also cuts different parts of their text."""
    for name in files:
        path = Path(name)
        if path.parent != RECORDINGS or path.suffix != ".jsonl":
            continue
        with (home / path).open("rb") as recording:
            raw = recording.read(MAX_RECORDING + 1)
        if len(raw) > MAX_RECORDING or not raw.endswith(b"\n"):
            raise ValueError(f"incomplete or oversized recording: {name}")
        content = raw.decode("utf-8")
        for line in content.removesuffix("\n").split("\n"):
            if not isinstance(json.loads(line), dict):
                raise ValueError(f"not a recorded message: {name}")
        files[name] = content
    return files


def decoded(value):
    """A file's or a row's text as the value it holds, when it holds JSON."""
    if isinstance(value, str) and value[:1] in "[{":
        try:
            return json.loads(value)
        except ValueError:
            return value
    return value


def noise(path: str, *do: str):
    """The entries of ``noise.json`` that say one of ``do`` of the value at ``path``."""
    return (rule for rule in NOISE if rule["do"] in do and re.fullmatch(rule["at"], path))


def simultaneous_lyrics(values: list) -> list:
    """An exact query and its search are sent together. Keep request counts and order across different tracks."""

    def title(entry):
        url = urlsplit(entry["path"])
        query = parse_qs(url.query)
        if url.path == "/api/get" and "track_name" in query:
            return " ".join(query["track_name"] + query.get("artist_name", [])).strip()
        if url.path == "/api/search" and "q" in query:
            return query["q"][0]
        return None

    out = list(values)
    for i in range(1, len(out)):
        first, second = out[i - 1], out[i]
        if first["method"] == second["method"] == "GET" and first["path"].startswith("/api/search?") and second["path"].startswith("/api/get?") and title(first) and title(first) == title(second):
            out[i - 1], out[i] = second, first
    return out


def listed(values: list, path: str) -> list:
    if path == "outside.web:lrclib.net":
        values = simultaneous_lyrics(values)
    if path == "stage" and len(values) >= 5:
        # On connect the second identical support state can reach the stage either side of the first pending decision.
        first, news, repeated = values[2:5]
        if (
            first == repeated
            and first[0] == news[0] == "to_stage"
            and first[1].get("type") == "support"
            and news[1].get("type") == "show"
            and news[1].get("ask") == "벨로디 앱을 고치는 일의 소식"
            and news[1].get("device") == first[1].get("device")
        ):
            values[3:5] = repeated, news
    for rule in noise(path, "sort", "once", "first", "apart"):
        alike = [ID.sub("<id>", canonical(one)) for one in values]  # which entry holds which id is told later, by its place
        if rule["do"] == "first":
            values = values[:1]
        elif rule["do"] == "once":
            values = [one for n, one in enumerate(values) if alike[n] not in alike[:n]]
        elif rule["do"] == "apart":
            values = [one for _, one in sorted(zip(alike, values), key=lambda pair: bool(re.search(rule["of"], pair[0])))]
        else:
            values = [one for _, one in sorted(zip(alike, values), key=lambda pair: pair[0])]
    return values


def quiet(value, path: str):
    """``value`` without what ``noise.json`` names."""
    if isinstance(value, dict):
        out = {}
        for key, one in value.items():
            for rule in noise(path, "rename"):
                key = re.sub(rule["of"], rule["to"], key)
            at = f"{path}.{key}" if path else key
            if not any(noise(at, "drop")):
                out[key] = quiet(one, at)
        return out
    if isinstance(value, list):
        return listed([quiet(one, f"{path}[]") for one in value], path)
    if isinstance(value, float) and any(noise(path, "round")):
        return round(value)
    if isinstance(value, str):
        for rule in noise(path, "sub"):
            value = re.sub(rule["of"], rule["to"], value)
    return value


class Names:
    """What differs from run to run by its nature, told alike."""

    def __init__(self, began: float, folders: dict):
        self.began, self.folders = began, folders
        self.ids: dict = {}

    def of(self, value, key: str = ""):
        if isinstance(value, dict):
            return {self.text(str(name)): self.of(one, "playlist.token" if key == "playlist" and name == "token" else str(name)) for name, one in value.items()}
        if isinstance(value, list):
            return [self.of(one, key) for one in value]
        if isinstance(value, str):
            if key in ("playlist", "playlist.token") and re.fullmatch(r"[0-9]{19}", value) and self.near(int(value) / 1e9):
                # Playlist IDs are time_ns() strings. Preserve identity across the phone and the saved list.
                return self.ids.setdefault(value, f"<id{len(self.ids) + 1}>")
            return self.text(value)
        if key in COUNTERS and isinstance(value, int) and self.near(value):
            return self.ids.setdefault(value, f"<id{len(self.ids) + 1}>")  # the stage counts its moments on from the second it began
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            for scale in (1, 1000):
                if self.near(value / scale):
                    return f"<t+{int(max(0, value / scale - self.began) // STEP_S) * STEP_S // 60}m>"
        return value

    def near(self, when: float) -> bool:
        return self.began - 60 <= when <= self.began + 40 * 86400

    def text(self, text: str) -> str:
        for name, folder in self.folders.items():
            text = text.replace(folder, f"<{name}>")
        text = DATE.sub(r"\1", text)
        text = COUNT.sub(lambda found: self.ids.setdefault(int(found[0]), f"<id{len(self.ids) + 1}>") if self.near(int(found[0])) else found[0], text)
        return ID.sub(lambda found: self.ids.setdefault(found[0], f"<id{len(self.ids) + 1}>"), text)


def comparable(record: dict) -> dict:
    """One record as it is compared: without its noise, and what differs by its nature told alike."""
    began, folders = record["began"], record["folders"]
    record = {key: value for key, value in record.items() if key not in NOT_COMPARED}
    files = {}
    for name, content in record["files"].items():
        if isinstance(content, dict):  # a database, its rows as texts
            files[name] = {"sqlite": {table: held | {"rows": [decoded(row) for row in held["rows"]]} for table, held in content["sqlite"].items()}}
        else:
            files[name] = content if Path(name).parent == RECORDINGS and name.endswith(".jsonl") else decoded(content)
            if name == ".local/share/velody/stage/foresight.json" and isinstance(files[name], dict):
                # Place expiry is 90 days away, beyond the range used to recognize nearby timestamps.
                for key, entry in files[name].get("kept", {}).items():
                    if key.startswith("place ") and isinstance(entry, list) and entry and isinstance(entry[0], float):
                        entry[0] = f"<expiry+{int((entry[0] - began) // STEP_S)} steps>"
    record = {key: quiet(value, key) for key, value in (record | {"files": files}).items()}
    names = Names(began, folders)
    later = ("stage", "outside", "programs", "files", "log", "end")  # the lines first: what they say in their order numbers the ids
    out: dict[str, Any] = {key: names.of(record[key]) for key in sorted(record, key=lambda key: (later.index(key) + 1 if key in later else 0, key != "phone", key))}
    for content in out["files"].values():  # the rows in an order that no id and no time decides any more
        if isinstance(content, dict) and "sqlite" in content:
            for table in content["sqlite"].values():
                table["rows"] = sorted(table["rows"], key=canonical)
    return out


def parting(a, b, labels, at: str = "") -> str:
    """Where two values part, and what stands there on each side."""
    if isinstance(a, dict) and isinstance(b, dict) and not (at.endswith("]") and a.keys() != b.keys()):  # two other things altogether
        for key in [*a, *(key for key in b if key not in a)]:
            path = f"{at}.{key}" if at else key
            if key not in a or key not in b:
                who = 0 if key in a else 1
                return f"{path}: only {labels[who]} has it: {short((a, b)[who][key])}"
            if canonical(a[key]) != canonical(b[key]):
                return parting(a[key], b[key], labels, path)
    if isinstance(a, list) and isinstance(b, list):
        for index, (one, other) in enumerate(zip(a, b)):
            if canonical(one) != canonical(other):
                return parting(one, other, labels, f"{at}[{index}]")
        who = 0 if len(a) > len(b) else 1
        rest = (a, b)[who][min(len(a), len(b)) :]
        return f"{at}: only {labels[who]} goes on: {short(rest)}"
    return f"{at}: {labels[0]} {short(a)} | {labels[1]} {short(b)}"


def differences(old: dict, new: dict, labels) -> list[str]:
    """What differs between two records, one line for each part that does."""
    a, b = comparable(old), comparable(new)
    said = []
    for key in [*a, *(key for key in b if key not in a)]:
        if canonical(a.get(key)) != canonical(b.get(key)):
            said.append(parting(a.get(key), b.get(key), labels, key))
    for label, record in zip(labels, (old, new)):
        for service, asked in record["outside"].items():
            said += [f"{label} asked what nobody expected of {service}: {short(one)}" for one in asked if one.get("unexpected")][:2]
        said += [f"{label} started what nobody expected: {one['program']} {short(one['argv'])}" for one in record["programs"] if one.get("unexpected")][:2]
    return said


def late(old: dict, new: dict, labels) -> list[str]:
    """The steps that took one side much longer than the other."""
    said = []
    for number, (one, other) in enumerate(zip(old["took"], new["took"]), 1):
        if abs(one - other) > max(SLACK_S, SLACK_SHARE * max(one, other)):
            said.append(f"step {number} took: {labels[0]} {one} s | {labels[1]} {other} s")
    return said
