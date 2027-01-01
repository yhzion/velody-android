"""A lesson: an explanation given like a teacher at the board.

It is written as a whole, checked by code and by a second reader, and only then performed. The voice belongs to the gateway: it
gets the sentences and tells when each of them sounds; the board follows it."""
from __future__ import annotations

import asyncio
import hashlib
import http.client
import json
import logging
import math
import re
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from html import escape

import assembly
import figures
import lesson_prompts as prompts
import models
import phrases
import roles
from common import DATA
from figures import Figure, Wrong

log = logging.getLogger("lesson")
BRANCHES = 10  # sentences numbered 11 to 19 belong to the question of step 1
SAY = 110  # characters he can follow in one step
READ_S = 60  # longer than this nobody reads
MENDS = 2  # so often a lesson with faults goes back to its author
KEPT = DATA / "lessons"  # those that have passed the check, one file each
KEEP = 40  # of them
STAGES = {"writing": "설명을 쓰고 있어요.", "checking": "다 썼고, 틀린 데가 없는지 확인하고 있어요.", "mending": "확인하다 고칠 데가 나와서 고치고 있어요."}
NOT_NOW = "지금은 설명을 준비할 수 없어요. 짧은 답이라도 필요하시면 말씀해 주세요."
DONT_KNOW = "이건 제가 찾은 자료만으로는 틀림없이 설명해 드릴 수가 없어요. 잘못 알려 드리느니 모른다고 말씀드릴게요."

# On a tall screen the board is above the words, on a wide one beside them.
TALL = {"title": "0.02 0 0.96 0.055", "board": "0.01 0.07 0.98 0.585", "aside": "0.05 0.66 0.9 0.12", "lead": "0.2 0.785 0.78 0.125", "velody": "0 0.795 0.18 0.12", "buttons": "0.2 0.915 0.6 0.06"}
NARROW = {**TALL, "board": "0.01 0.07 0.98 0.54", "aside": "0.05 0.61 0.9 0.12"}  # folded: the card of a question is higher there
WIDE = {"title": "0.64 0.02 0.35 0.12", "board": "0 0 0.62 1", "aside": "0.64 0.6 0.35 0.18", "lead": "0.64 0.17 0.35 0.4", "velody": "0.72 0.79 0.18 0.13", "buttons": "0.64 0.92 0.35 0.08"}
SCENE = ('<cue id="scene" op="scene" palette="#1b2833 #8ec5ff #ffd479 #ff9fb2 #9be3b0" ink="#f4f1e8" '
         'bg="radial-gradient(130% 100% at 50% 30%,#22323f,#18232d 70%)"></cue>')
BUTTONS = "".join(f'<button data-do="{do}" title="{name}"><svg viewBox="0 0 24 24" width="1.5em" height="1.5em" fill="none" stroke="currentColor" stroke-width="2.4" '
                  f'stroke-linecap="round" stroke-linejoin="round"><path d="{d}"/></svg><span>{name}</span></button>'
                  for do, name, d in (("back", "Back", "M15 5l-7 7 7 7"), ("pause", "Pause", "M9 5v14M15 5v14"), ("next", "Next", "M9 5l7 7-7 7")))


# ------------------------------------------------------------------ what a script says

@dataclass
class Line:
    """One thing she says, and the moments at which she names something: (character, name on the board)."""

    n: int
    say: str
    marks: list[tuple[int, str]] = field(default_factory=list)


MARK = re.compile(r"\{\s*(\w+)\s*\|([^{}|]*)\}")


def line(n: int, written: str) -> Line:
    """``여기 {a|짧은 변}`` as it is spoken."""
    marks, say, at = [], "", 0
    for m in MARK.finditer(written):
        say += written[at:m.start()]
        marks.append((m[1], len(say), m[2]))
        say += m[2]
        at = m.end()
    say += written[at:]
    spoken = phrases.spoken(say)
    placed, start = [], 0
    for name, _, words in marks:
        found = spoken.find(phrases.spoken(words), start)
        if found >= 0:
            placed.append((found, name))
            start = found
    return Line(n, spoken, placed)


NUMBER = re.compile(r"(?<![\d.,])(\d[\d,]*(?:\.\d+)?)\s?(조(?!각)|억|만(?!큼|한)|천(?!천))?")
UNITS = {"조": 10**12, "억": 10**8, "만": 10**4, "천": 1000}
SPOKEN_SUM = re.compile(r"(\d[\d,.]*\d|\d)((?:\s*(?:더하기|빼기|곱하기|나누기)\s*(?:\d[\d,.]*\d|\d))+)\s*(?:은|는|이|가|을|를|하면|이면|면)\s*(?:딱\s*|약\s*)?(\d[\d,.]*\d|\d)")
SPOKEN = {"더하기": "+", "빼기": "-", "곱하기": "*", "나누기": "/"}
SQUARES = str.maketrans({"²": "**2", "³": "**3", "×": "*", "·": "*", "÷": "/", "−": "-", "–": "-", ",": ""})


def numbers(text: str) -> list[tuple[float, float]]:
    """The numbers in a text, each with how far it may be off as it is written."""
    out = []
    for m in NUMBER.finditer(text):
        unit = UNITS.get(m[2], 1)
        digits = m[1].replace(",", "")
        out.append((float(digits) * unit, 0.5 * unit * 10.0 ** -len(digits.partition(".")[2]) if unit > 1 or "." in digits else 0.5 if float(digits) > 20 else 1e-6))
    return out


def sums_wrong(text: str) -> list[str]:
    """Calculations that are said and do not come out."""
    wrong = []
    for m in SPOKEN_SUM.finditer(text):
        expression = re.sub("|".join(SPOKEN), lambda w: SPOKEN[w[0]], m[1] + m[2]).replace(",", "")
        result, (said, slack) = _worth(expression), numbers(m[3])[0]
        if result is not None and abs(result - said) > max(slack, 1e-6):
            wrong.append(f'"{m[0]}" is not so, it is {result:.6g}')
    return wrong


def _worth(expression: str) -> float | None:
    """What a written calculation comes to; None when it is none."""
    if not re.fullmatch(r"[\d\s.+*/()-]+", expression) or not re.search(r"\d", expression):
        return None
    try:
        value = Figure().value(expression)
    except Wrong:
        return None
    return float(value) if isinstance(value, (int, float)) else None


def sides(text: str) -> list[float | None]:
    """A label like "3² + 4² = 25" as the worth of each side; None for a side that is no calculation."""
    plain = re.sub(r"[가-힣a-zA-Z°%㎡]+$", "", text.translate(SQUARES).strip())
    return [_worth(re.sub(r"[가-힣a-zA-Z°%㎡]+$", "", side.strip())) for side in re.split(r"[=≈]", plain)]


# ------------------------------------------------------------------ a script, performed on paper

class Script:
    """What the writer has sent, carried out: the figure, the lines, and what is wrong with it."""

    def __init__(self, raw: dict, facts: str, size: tuple[int, int]):
        self.raw, self.facts, self.size = raw, facts, size
        self.steps = [s for s in raw.get("steps") or () if isinstance(s, dict) and isinstance(s.get("say"), str)]
        self.figure = Figure()
        self.lines: dict[int, Line] = {}
        self.faults: list[tuple[int, str]] = []  # (step, what is wrong)
        self.known = [v for v, _ in numbers(facts)]
        self.truths: dict[int, float | None] = {}  # of the questions
        self.worked: dict[int, list[tuple[str, object]]] = {}  # every claim with what it comes to, on the board as it stands in its step
        self.assembly = "parts" in raw
        if self.assembly:
            parts = assembly.validate(raw)
            self.lines = {k * BRANCHES: line(k * BRANCHES, assembly.marked(step["say"], parts)) for k, step in enumerate(self.steps, 1)}
            self.acts = {}
            self.svg = assembly.figure(parts, size)
            for k, spoken in enumerate(self.lines.values(), 1):
                if len(spoken.marks) != 1 or spoken.marks[0][0] != 0 or not spoken.say or len(spoken.say) > 80 or spoken.marks[0][1] not in parts:
                    raise ValueError("invalid narration mark")
                self.faults.extend((k, why) for why in sums_wrong(spoken.say))
                for v, slack in numbers(spoken.say):
                    if not any(abs(v - known) <= slack for known in self.known):
                        self.faults.append((k, "number not in the sources"))
            return
        for k, step in enumerate(self.steps, 1):
            for statement in step.get("board") or ():
                self.figure.add(str(statement), k)
            self.worked[k] = [(str(claim), self._work_out(str(claim))) for claim in step.get("claims") or ()]
            if isinstance(step.get("ask"), dict):
                truth = self._work_out(str(step["ask"].get("about")))
                self.truths[k] = float(truth) if isinstance(truth, (int, float)) and not isinstance(truth, bool) else None
            self.lines[k * BRANCHES] = line(k * BRANCHES, step["say"])
            for i, said in enumerate(self.branches(step), 1):
                self.lines[k * BRANCHES + i] = line(k * BRANCHES + i, said)
        self.faults += [(k, f"board: {why}") for k, why in self.figure.faults]
        self.svg, acts, lost = figures.draw(self.figure, *size)
        self.acts = {k * BRANCHES: some for k, some in acts.items()}
        self.faults += [(k, f'there is no free place on the board for "{what}"; name less or use fewer words') for k, what in lost]
        if not 3 <= len(self.steps) <= 9:
            self.faults.append((0, f"{len(self.steps)} steps; 5 to 8 are wanted"))
        for k, step in enumerate(self.steps, 1):
            self._check(k, step)

    def _work_out(self, expression: str):
        try:
            return self.figure.value(expression)
        except Wrong as exc:
            return exc

    @staticmethod
    def branches(step: dict) -> list[str]:
        ask = step.get("ask") if isinstance(step.get("ask"), dict) else {}
        return [str(ask.get("right") or ""), str(ask.get("else") or ""), *(str(m.get("say") or "") for m in Script.mistakes(ask))] if ask else []

    @staticmethod
    def mistakes(ask: dict) -> list[dict]:
        return [m for m in ask.get("mistakes") or () if isinstance(m, dict)][:BRANCHES - 4]

    def _check(self, k: int, step: dict) -> None:
        def fault(why: str) -> None:
            self.faults.append((k, why))
        here = set(self.known) | self.figure.numbers() | {v for c in step.get("claims") or () for v, _ in numbers(str(c))}  # those that are not so are faults themselves
        for claim, value in self.worked[k]:
            if isinstance(value, Wrong):
                fault(f"claim {claim}: {value}")
            elif value is not True:
                fault(f"claim {claim}: it is not so" + (f", it comes to {value:.6g}" if isinstance(value, float) else ""))
        for said in [l for n, l in self.lines.items() if n // BRANCHES == k]:
            if not said.say:
                fault("a sentence is missing")
                continue
            for _, name in said.marks:
                if not self.figure.seen(name, k):
                    fault(f'"{said.say}" points at {name}, which does not stand on the board in this step')
            if len(said.say) > SAY:
                fault(f'"{said.say[:40]}..." has {len(said.say)} characters; at most 80')
            for why in sums_wrong(said.say):
                fault(why)
            results = {numbers(m[3])[0][0] for m in SPOKEN_SUM.finditer(said.say)}
            for value, slack in numbers(said.say):
                if not any(abs(value - v) <= slack or abs(value / 100 - v) < 1e-9 for v in here | results):
                    fault(f'"{said.say}" says {value:.10g}, which is neither on the board nor in the sources')
        if not self.lines[k * BRANCHES].marks:
            fault("this step points at nothing on the board")
        if not isinstance(step.get("ask"), dict):
            if k == len(self.steps) - 1:
                fault('the step before the last has to give him a task of his own, with "ask"')
            elif re.search(r"(?:얼마|몇)[^.?!]*\?", self.lines[k * BRANCHES].say) and k > 1:
                fault('it asks him for a number without "ask", so nobody waits for his answer')
        for part in self.figure.parts:
            if isinstance(part.shape, figures.Label) and part.first[0] == k:
                self._check_label(part, fault, here)
        if isinstance(ask := step.get("ask"), dict):
            self._check_ask(k, ask, fault)
        elif k < len(self.steps) and not (self.steps[k].get("board") or self.steps[k].get("ask")) and k + 1 < len(self.steps):
            self.faults.append((k + 1, "nothing happens on the board in this step"))

    def _check_label(self, part, fault, here: set[float]) -> None:
        text, target = part.shape.text, part.shape.target
        worths = [w for w in sides(text) if w is not None]
        if len(worths) > 1 and max(worths) - min(worths) > 0.01 * max(map(abs, worths)):
            fault(f'the words "{text}" are a calculation that does not come out')
        own = set(self.figure.measures(target).values()) if isinstance(target, figures.Shape) else set()
        if isinstance(target, figures.Polygon):  # it may be cut into tiles
            own |= {float(self.figure.do_count(p.shape)) for p in self.figure.parts if isinstance(p.shape, figures.Tiles) and p.scene == part.scene
                    and abs(self.figure.do_area(p.shape) - self.figure.do_area(target)) < 1e-6}
        if re.search(r"\d\s*[a-zA-Z]|[a-zA-Z]\s*[\d²³]", text):
            return  # algebra: the letters stand for any number
        single = len(worths) == 1 and re.fullmatch(r"\D*[\d,.]+\D*", text) and not ("°" in text and "degrees" not in self.figure.measures(target))
        for value, slack in numbers(text) if not single else [(w, 0.005 * abs(w) + 1e-6) for w in worths]:
            if isinstance(target, figures.Shape) and own and not any(abs(value - v) <= slack for v in own):
                if (not single or isinstance(target, (figures.CellMark, figures.Bar, figures.Arrow))) and any(abs(value - v) <= slack for v in here):
                    continue
                fault(f'the words "{text}" do not agree with what is measured there: ' + ", ".join(f"{w} {v:.4g}" for w, v in self.figure.measures(target).items()))
            elif not own and not any(abs(value - v) <= slack for v in here):
                fault(f'the number in "{text}" is neither on the board nor in the sources')

    def _check_ask(self, k: int, ask: dict, fault) -> None:
        truth = self.truths[k]
        if truth is None:
            return fault(f'"about": {ask.get("about")} is no measure of the board')
        choices = [str(c) for c in ask.get("choices") or ()]
        if not 2 <= len(choices) <= 4 or not any(self.agrees(c, truth) for c in choices):
            fault(f"the right answer is {truth:.6g}; it has to be one of 2 to 4 choices")
        if k == len(self.steps):
            fault("nobody tells him the answer: the last step gives it and asks nothing")
        for part in self.figure.parts:
            if isinstance(part.shape, figures.Label) and part.first[0] <= k <= part.last[0] and part.last[0] > k and any(w is not None and self.agrees(f"{w:.6g}", truth) for w in sides(part.shape.text)):
                fault(f'the answer {truth:.6g} stands on the board already ("{part.shape.text}") while he is asked for it')
        for mistake in self.mistakes(ask):
            if self.agrees(str(mistake.get("answer")), truth):
                fault(f"{mistake.get('answer')} is the right answer, no mistake")

    @staticmethod
    def agrees(text: str, value: float) -> bool:
        return any(abs(v - value) <= max(slack, 1e-6) for v, slack in numbers(text))

    # -- for the second reader

    def told(self) -> list[str]:
        """Every step as somebody hears and sees it."""
        if self.assembly:
            return assembly.describe(self.raw)
        rows = []
        for k, step in enumerate(self.steps, 1):
            board = "\n".join(f"  {row}" for row in self.figure.told(k)) or "  nothing new"
            claims = "; ".join(map(str, step.get("claims") or ())) or "none"
            row = f'Step {k}. She says: "{self.lines[k * BRANCHES].say}"\nOn the board, in this order:\n{board}\nWorked out and true: {claims}\nRests on: {", ".join(map(str, step.get("rests") or ()))}'
            if isinstance(ask := step.get("ask"), dict):
                row += f'\nHe answers. Right is {self.truths[k]}. Then she says: "{self.lines[k * BRANCHES + 1].say}"'
                row += "".join(f'\nIf he says {m.get("answer")}: "{self.lines[k * BRANCHES + 3 + i].say}"' for i, m in enumerate(self.mistakes(ask)))
                row += f'\nFor any other answer: "{self.lines[k * BRANCHES + 2].say}"'
            rows.append(row)
        return rows

    def without(self, bad: set[int]) -> dict:
        """The script without some steps; what they put on the board comes with the next one, which may need it."""
        steps, waiting = [], []
        for k, step in enumerate(self.steps, 1):
            broken = {why.split(": ")[1] for at, why in self.faults if at == k and why.startswith("board: ")}
            board = [s for s in step.get("board") or () if str(s).strip()[:120] not in broken]
            if k in bad:
                waiting += board
            else:
                steps.append({**step, "board": [*waiting, *board]})
                waiting = []
        return {**self.raw, "steps": steps}


# ------------------------------------------------------------------ writing and checking it

class Unknown(Exception):
    """She does not know; the text is what she says about it."""


def authors() -> list[dict]:
    """The lesson writer and its fallbacks, in order."""
    return roles.load_roles()["lesson"]


def author() -> dict:
    """The preferred lesson writer."""
    return authors()[0]


async def _ask(system: str, user: str, limit: float, who: dict | None = None) -> tuple[str, str]:
    who = who or author()
    stop, out = threading.Event(), []
    try:
        async with asyncio.timeout(min(limit, who["timeout"])):
            try:
                await asyncio.to_thread(models.stream_model, who["model"], system, user, out.append, stop, 24000, effort=who["reasoning_effort"])
            except (OSError, http.client.HTTPException) as exc:
                raise ConnectionError(f"{who['model']} was lost: {exc}") from exc
    finally:
        stop.set()
    return "".join(out), who["model"]


async def _say_with_model(system: str, user: str, limit: float = math.inf) -> tuple[dict, str]:
    """The answer and the model that wrote it, trying each lesson fallback in order. What a provider's filter declines is an answer: nobody else is asked."""
    last = None
    for who in authors():
        for attempt in range(2):
            try:
                text, model = await _ask(system, user, limit, who)
                raw, _ = json.JSONDecoder(strict=False).raw_decode(text[max(0, text.find("{")):])
                if not isinstance(raw, dict):
                    raise ValueError("no object")
                return raw, model
            except ConnectionError as exc:
                last = exc
                if attempt == 0:
                    log.warning("%s; once more", exc)
                    continue
                break
            except (TimeoutError, ValueError, models.Refused) as exc:
                last = exc
                break
    if last is not None:
        raise last
    raise ConnectionError("no lesson model is available")


async def _say(system: str, user: str, limit: float = math.inf) -> dict:
    """What the author answers, as an object."""
    raw, _ = await _say_with_model(system, user, limit)
    return raw


async def _read(ask: str, rows: list[str], script: Script) -> tuple[list[tuple[int, str]], bool]:
    """What a second reader finds wrong, who sees only the sources, the sentences and the measured board."""
    user = prompts.read_prompt(ask, rows, script.told())

    async def verdict():
        found = await _say(prompts.READER, user, READ_S)
        if not isinstance(found.get("heart"), bool) or not isinstance(found.get("faults"), list):
            raise ValueError("incomplete lesson review")
        faults = []
        for fault in found["faults"]:
            step = fault.get("step") if isinstance(fault, dict) else None
            if type(step) is not int or not 1 <= step <= len(script.steps):
                raise ValueError("unknown lesson step in review")
            if not all(isinstance(fault.get(k), str) and fault[k].strip() for k in ("what", "why")):
                raise ValueError("incomplete lesson fault")
            faults.append((step, f'"{fault["what"]}": {fault["why"]}'))
        return faults, found["heart"]

    try:
        return await verdict()
    except (TimeoutError, ValueError, OSError, RuntimeError) as exc:
        log.warning("nobody has read the lesson, once more: %s", str(exc)[:160])
        return await verdict()


def keep(ask: str, script: Script, model: str) -> str:
    """Puts a lesson that is right away for the next time he asks; returns its key."""
    KEPT.mkdir(parents=True, exist_ok=True)
    key = f"{time.strftime('%Y%m%d-%H%M%S')}-{hashlib.sha1(ask.encode()).hexdigest()[:8]}"
    (KEPT / f"{key}.json").write_text(json.dumps({"ask": ask, "model": model, "facts": script.facts, "script": script.raw}, ensure_ascii=False))
    for old in sorted(KEPT.glob("*.json"))[:-KEEP]:
        old.unlink()
    return key


def kept(key: str, size: tuple[int, int]) -> Script | None:
    """A lesson that was put away, drawn for this screen."""
    try:
        put = json.loads((KEPT / f"{re.sub(r'[^0-9a-f-]', '', key)}.json").read_text())
        return Script(put["script"], put["facts"], size)
    except (OSError, ValueError, KeyError) as exc:
        log.warning("no kept lesson %s: %s", key, exc)
        return None


async def prepare(ask: str, facts: dict, size: tuple[int, int], tell: Callable[[str], None] = lambda _: None, before: Script | None = None, on_model: Callable[[str], None] | None = None) -> Script:
    """The whole lesson, written and checked. Raises ``Unknown`` when there is none that is right. ``before``: the one he has had and wants in another way."""
    began = time.monotonic()
    rows = prompts.sources(facts)
    known = "\n".join([*rows, ask])
    user, writer = prompts.write_prompt(ask, rows, [before.lines[k * BRANCHES].say for k in range(1, len(before.steps) + 1)] if before else ()), prompts.writer(plans=author()["reasoning_effort"] == "none")
    script = None
    model = ""
    if assembly.requested(ask, facts):
        raw, model = await _say_with_model(assembly.PROMPT, user)
        if raw.get("cannot"):
            raise Unknown(phrases.spoken(str(raw["cannot"])))
        if "parts" in raw:
            try:
                script = await asyncio.to_thread(Script, raw, known, size)
                writer = assembly.PROMPT
            except ValueError:
                log.warning("invalid 3D lesson, trying the ordinary board")
    if script is None:
        raw, model = await _say_with_model(writer, user)
        if raw.get("cannot"):
            raise Unknown(phrases.spoken(str(raw["cannot"])))
        if "parts" in raw:
            raise ValueError("unexpected 3D lesson")
        script = await asyncio.to_thread(Script, raw, known, size)
    if on_model:
        on_model(model)
    wrote = time.monotonic() - began
    tell("checking")
    log.info("lesson on %r written in %.1fs: %d steps, code finds %s", ask[:60], wrote, len(script.steps), script.faults)
    faults, heart = await _read(ask, rows, script)
    for _ in range(MENDS):
        if not (script.faults or faults):
            break
        log.info("the reader finds %s", faults)
        tell("mending")
        listed = [f"step {k}: {why}" if k else why for k, why in [*script.faults, *faults]]
        try:
            revision = await _say(writer, f"{user}\n\nThis is what you wrote:\n{json.dumps(script.raw, ensure_ascii=False)}\n\n{prompts.mend_prompt(listed)}")
            if ("parts" in revision) != script.assembly:
                raise ValueError("the board type changed")
            again = await asyncio.to_thread(Script, revision, known, size)
            script = again if len(again.steps) >= 3 else script
        except (TimeoutError, ValueError) as exc:
            log.warning("the lesson was not mended: %s", str(exc)[:160])
            break
        faults, heart = await _read(ask, rows, script)
        log.info("mended after %.1fs: code finds %s, the reader %s", time.monotonic() - began, script.faults, faults)
    doubted = faults or not heart
    if script.assembly and (script.faults or faults or not heart):
        raise Unknown(DONT_KNOW if doubted else NOT_NOW)
    for _ in range(4):  # what is still wrong is left out
        bad = {k for k, _ in [*script.faults, *faults] if k}
        if not bad:
            break
        script, faults = await asyncio.to_thread(Script, script.without(bad), known, size), []
    if not heart or len(script.steps) < 3 or any(k for k, _ in script.faults):
        raise Unknown(DONT_KNOW if doubted else NOT_NOW)
    log.info("lesson on %r ready after %.1fs with %d steps", ask[:60], time.monotonic() - began, len(script.steps))
    return script


# ------------------------------------------------------------------ on the screen

def place_of(hello: dict) -> dict[str, str]:
    w, h = hello.get("w", 1), hello.get("h", 2)
    return WIDE if w > h else NARROW if w < 600 else TALL


def board_size(hello: dict) -> tuple[int, int]:
    safe = hello.get("safe") or {}
    w, h = safe.get("w") or hello.get("w", 475), safe.get("h") or hello.get("h", 751)
    _, _, across, down = map(float, place_of(hello)["board"].split())
    return round(w * across), round(h * down)


def opening(hello: dict, words: str) -> list[str]:
    """While it is being prepared: an empty board, and she thinks about it."""
    at = place_of(hello)
    return [SCENE, f'<cue op="velody" id="velody" place="{at["board"]}" mood="think" palette="#8ec5ff #ffd479 #ff9fb2" shape="0.4"></cue>',
            f'<cue id="lead" layer="text" place="{at["lead"]}">{_words(words)}</cue>']


def _words(text: str) -> str:
    return f"<p style=\"margin:0;font:500 1em/1.4 'Gowun Dodum','Noto Sans KR';text-wrap:balance\">{escape(text)}</p>"


def cues(script: Script, hello: dict) -> list[str]:
    """The board with everything that will ever stand on it, and every sentence; ``lesson.js`` shows what is due."""
    at = place_of(hello)
    lines = "".join(f'<p data-line="{l.n}" style="grid-area:1/1;align-self:center;visibility:hidden;margin:0">{escape(l.say)}</p>' for l in script.lines.values() if l.say)
    return [f'<cue op="velody" id="velody" place="{at["velody"]}" mood="talk"></cue>',
            f'<cue id="title" layer="info" place="{at["title"]}">{_words(str(script.raw.get("title") or "")[:24])}</cue>',
            f'<cue id="board" layer="art" place="{at["board"]}">{script.svg}</cue>',
            f'<cue id="lead" layer="text" split="words" place="{at["lead"]}" align="start center"><div style="display:grid;font:500 1em/1.35 \'Gowun Dodum\',\'Noto Sans KR\';text-wrap:pretty">{lines}</div></cue>',
            f'<cue id="buttons" layer="front" place="{at["buttons"]}"><div style="display:flex;gap:1.4em;justify-content:center;font:500 1em \'Noto Sans KR\'">{BUTTONS}</div></cue>']


def beside(script: Script, about: str, his: float, truth: float, hello: dict) -> str | None:
    """His answer and the true one side by side, to scale: as areas, lengths, angles, or else as bars. What is divided is a number, no angle or area any more."""
    at = place_of(hello)["aside"]
    safe = hello.get("safe") or {}
    w, h = (round(float(v) * (safe.get(k) or hello[k])) for v, k in zip(at.split()[2:], "wh"))
    if his <= 0 or truth <= 0 or his > 1e12:
        return None
    paper = Figure()
    mine, true = f'"말씀하신 {his:,.10g}"', '"실제 크기"'
    kind = "" if "/" in about else about
    if "area" in kind or "count" in kind:
        a, b = math.sqrt(his), math.sqrt(truth)
        paper.add(f"x = square(point(0, 0), point({a}, 0), away=point(0, -1), color='pink', dashed=True)", 1)
        paper.add(f"y = square(point({a + 0.9 * max(a, b)}, 0), point({a + 0.9 * max(a, b) + b}, 0), away=point(0, -1), color='yellow')", 1)
    elif "degrees" in kind and his < 360:
        for name, x, degrees, look in (("x", 0, his, "color='pink', dashed=True"), ("y", 3, truth, "color='yellow'")):
            paper.add(f"{name}o = point({x}, 0)", 1)
            paper.add(f"{name}a = shift({name}o, 1.4, 0)", 1)
            paper.add(f"{name}b = turn({name}a, {name}o, {degrees})", 1)
            paper.add(f"segment({name}o, {name}a, {look})", 1)
            paper.add(f"segment({name}o, {name}b, {look})", 1)
            paper.add(f"{name} = angle({name}a, {name}o, {name}b, {look})", 1)
    else:
        up = max(his, truth) * min(h - 8, 76) / (w - 8)  # room for both names between the lines, each beside its own
        paper.add(f"x = segment(point(0, {up}), point({his}, {up}), color='pink', dashed=True)", 1)
        paper.add(f"y = segment(point(0, 0), point({truth}, 0), color='yellow')", 1)
    paper.add(f"label(x, {mine})", 1)
    paper.add(f"label(y, {true})", 1)
    svg = figures.draw(paper, w, h)[0].replace(' style="display:none"', "")  # it is all there at once
    log.info("his answer %.6g beside %.6g: drawn %.4f to 1", his, truth, his / truth)
    return f'<cue id="aside" layer="art" place="{at}">{svg}</cue>' if svg else None


# ------------------------------------------------------------------ performing it

class Lecture:
    """One lesson on one device. ``session`` is the director's; it ends when something else takes the screen."""

    def __init__(self, session, sid: str, req: str):
        self.session, self.sid, self.req = session, sid, req
        self.script: Script | None = None
        self.ask = self.model = ""
        self.begun = False  # it has the screen for its board
        self.over = False  # nothing more of it is said
        self.moment: int | None = None  # the number of its screen: nothing of it comes on a later one
        self.tried: set[int] = set()  # what she has said to his answers

    async def prepare(self, ask: str, req: dict, look: Callable) -> None:
        """Gets it ready beside whatever else happens, and tells the voice. As long as nothing else is on the screen, he sees her at it."""
        s = self.session
        self.ask, self.model = ask, author()["model"]
        if key := req.get("kept"):
            self.script = await asyncio.to_thread(kept, key, board_size(s.hello))
            if self.script is None:
                return await self._tell(gone=key)
            return await self._ready(key)
        if not s.singing():
            s.leave()
            s.lecture = self
            await self._takes_screen()
            for cue in opening(s.hello, str(req.get("wait") or "")):
                await self._put(cue)
        loop = asyncio.get_running_loop()
        try:
            facts = await look()
            await self._stage("writing")
            self.script = await prepare(ask, facts, board_size(s.hello), lambda what: loop.create_task(self._stage(what)),
                                        await asyncio.to_thread(kept, req["before"], board_size(s.hello)) if req.get("before") else None,
                                        on_model=lambda model: setattr(self, "model", model))
        except Exception as exc:  # noqa: BLE001 - whatever it was, he is waiting and has to know
            if not isinstance(exc, Unknown):
                log.exception("no lesson on %r", ask[:60])
            why = str(exc) if isinstance(exc, Unknown) else NOT_NOW
            await self._words(why)
            await self._tell(cannot=why)
        else:
            await self._ready(await asyncio.to_thread(keep, ask, self.script, self.model))

    async def _ready(self, key: str) -> None:
        await self._tell(key=key, title=str(self.script.raw.get("title") or self.ask)[:40], watched=self.session.watched(),
                         steps=[{"n": k * BRANCHES, "say": self.script.lines[k * BRANCHES].say, **self._question(step)} for k, step in enumerate(self.script.steps, 1)])

    async def _stage(self, what: str) -> None:
        """How far it is: for the voice, and on the screen if he still sees her at it."""
        await self._words(STAGES[what])
        await self._tell(news=what, say=STAGES[what])

    async def _words(self, text: str) -> None:
        if self.session.lecture is self and not self.begun:
            await self._put(f'<cue id="lead" layer="text" place="{place_of(self.session.hello)["lead"]}">{_words(text)}</cue>')

    async def _takes_screen(self) -> None:
        s = self.session
        s.resting = False
        self.moment = await s.send({"type": "moment"})
        await s.send({"type": "say", "text": self.ask}, self.moment)
        await s.send({"type": "stream", "id": self.sid, "state": "start", "model": self.model}, self.moment)

    async def begin(self) -> None:
        """The board goes up; from here on it follows her voice."""
        s = self.session
        if self.script is None:
            return
        if s.lecture is not self or not self.begun:
            size = board_size(s.hello)
            if self.script.size != size:  # the phone has been folded or turned meanwhile
                self.script = await asyncio.to_thread(Script, self.script.raw, self.script.facts, size)
            s.leave()
            s.lecture, self.begun, self.over = self, True, False
            s.record("lesson", self.model)
            await self._takes_screen()
            for cue in [SCENE, *cues(self.script, s.hello)]:
                await self._put(cue)
            await s.send({"type": "lesson", "stream": self.sid, "acts": self.script.acts}, self.moment)
        await self._tell(began=True)

    @staticmethod
    def _question(step: dict) -> dict:
        ask = step.get("ask")
        return {"ask": [str(c)[:24] for c in ask["choices"]]} if isinstance(ask, dict) else {}

    async def _put(self, cue: str) -> None:
        await self.session.send({"type": "cue", "stream": self.sid, "xml": cue}, self.moment)

    async def _tell(self, **what) -> None:
        await self.session.tell({"type": "lesson", "id": self.req, **what})

    async def saying(self, msg: dict) -> None:
        """She says a piece of a line now: the board moves with it."""
        if self.script is None:
            return
        self.over = bool(msg.get("done"))
        if self.over:
            await self.session.send({"type": "saying", "stream": self.sid, "done": True}, self.moment)
            return
        said = self.script.lines.get(msg["n"])
        if said is None:
            return
        start, end, lasts = msg["from"], max(msg["to"], msg["from"] + 1), msg["lasts"]
        each = lasts / (end - start)  # s for a character
        marks = [[round((at - start) * each, 3), name] for at, name in said.marks if start <= at < end]
        if start == 0 and msg["n"] % BRANCHES == 0:
            await self._put('<cue op="remove" id="aside"></cue>')
        await self.session.send({"type": "saying", "stream": self.sid, "n": msg["n"], "from": start, "to": end, "wait": msg["wait"], "lasts": lasts,
                                 "whole": round(each * len(said.say), 3), "marks": marks, "names": [[round(at * each, 3), name] for at, name in said.marks]}, self.moment)

    async def answered(self, n: int, words: str) -> None:
        """What she says to his answer. A wrong one is drawn beside the true one."""
        if self.script is None or self.script.assembly:
            return
        step = self.script.steps[n // BRANCHES - 1]
        ask = step["ask"]
        truth = self.script.truths[n // BRANCHES]
        his = sorted(v for v in ({v for v, _ in numbers(words)} or phrases.numbers_in(words)))
        verdict, k = "else", 2
        if any(abs(v - truth) <= max(0.005 * abs(truth), 1e-6) for v in his):
            verdict, k = "right", 1
        elif his:
            verdict = "wrong"
            k = next((3 + i for i, m in enumerate(Script.mistakes(ask)) if any(Script.agrees(str(m.get("answer")), v) for v in his)), 2)
            if n + k in self.tried:  # not the same words again
                k = 2
            if cue := beside(self.script, str(ask["about"]), his[-1], truth, self.session.hello):
                await self._put(cue)
        self.tried.add(n + k)
        log.info("he says %r: %s (it is %.6g)", words[:60], verdict, truth)
        await self._tell(heard=n, verdict=verdict, steps=[{"n": n + k, "say": self.script.lines[n + k].say}])

