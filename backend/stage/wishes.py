"""What he asks of the songs while they play: Korean under foreign lines, and how it all looks. It holds for the songs that follow and
for the next session, until he takes it back."""
from __future__ import annotations

import asyncio
import contextlib
import hashlib
import http.client
import json
import logging
import re
import threading
import time
from collections.abc import AsyncIterator

import models
from common import DATA

log = logging.getLogger("wishes")
FILE = DATA / "wishes.json"
TRANSLATED = DATA / "translated"
KEPT = 4  # so many wishes for the looks are heeded, the last ones
SIZE = 0.6, 2.0  # the smallest and the largest that the words become
TRANSLATORS = ("anthropic/claude-opus-5-6", "anthropic/claude-sonnet-5-6", "zai/glm-5.4")  # by taste; the first one's first line takes 1.7 s
RIVAL_S = 3.5  # a translator that has not said a line by then gets a rival
COLORS = {"노란|노랑|yellow": "#ffe14d", "빨간|빨강|red": "#ff5a4f", "파란|파랑|blue": "#5aa9ff", "초록|녹색|green": "#5fe08a", "하얀|하양|흰|white": "#ffffff",
          "검은|검정|까만|black": "#101014", "분홍|핑크|pink": "#ff8fc7", "보라|purple": "#b48cff", "주황|orange": "#ff9d42", "하늘색": "#8fd8ff", "금색|gold": "#f2c14e"}
LETTERS = r"(?:글자|글씨|가사|자막|번역|text|letters?|words|lyrics?)"
HANGUL = re.compile(r"[가-힣]")

TRANSLATE = """You write the Korean lines that stand small under a foreign song while it is sung, as the best fan translators in Korea do for \
listeners who love the song.

First take the whole song in: who speaks to whom, what happened, what its images stand for, what the song is known to be about. Then \
write every line as what it means in this song, in the Korean that Korean listeners would use themselves.
- Metaphors and idioms by their sense, slang by the slang of today. Never word for word: "I'm blinded by the lights" is not "나는 빛에 \
의해 눈이 먼다" but "불빛에 눈이 멀 것 같아".
- One voice from the first line to the last: 반말 or 존댓말, whichever this singer would use, with the same words for "I" and "you"; leave \
them out where Korean does.
- Short enough to be read while it is sung: hardly longer than the original sounds, never over 24 syllables, no full stop.
- A sentence that runs over several lines is spread over them so that each line reads on its own.
- What is sung again is written again in exactly the same words.
- Every line that is asked for becomes Korean, also an English one in the middle of a Japanese song. Names stay as they are, also \
those of places (Sin City is 씬 시티, not a city of sin); interjections beside the words (oh, ooh, baby, hey) are left out.

Answer with nothing but the lines, one per row, as `number|Korean`, in the order in which the numbers are asked for. For a line that is \
only sounds (oh, la la, yeah): `number|-`."""


def _all() -> dict:
    with contextlib.suppress(OSError, ValueError):
        return json.loads(FILE.read_text())
    return {}


def of(device: str) -> dict:
    """{"translation": whether, "looks": what he said about them, "size": how much larger the words are than the director has them,
    "color": theirs, None for the director's}."""
    return {"translation": False, "looks": [], "size": 1.0, "color": None, **_all().get(device, {})}


def add(device: str, translation: bool | None = None, text: str | None = None) -> dict:
    """One more wish. An empty text takes back everything he has said about the looks."""
    wishes = of(device)
    if translation is not None:
        wishes["translation"] = translation
    if text is not None:
        text = text.strip()
        wishes["looks"] = [*wishes["looks"], text][-KEPT:] if text else []
        wishes["size"] = min(max(wishes["size"] * sized(text), SIZE[0]), SIZE[1]) if text else 1.0
        wishes["color"] = (colored(text) or wishes["color"]) if text else None
    FILE.write_text(json.dumps({**_all(), device: wishes}, ensure_ascii=False))
    return wishes


def sized(text: str) -> float:
    """By how much he wants the words larger or smaller."""
    if not re.search(LETTERS, text, re.I):
        return 1.0
    return 1.4 if re.search(r"크게|키워|키우|커지|커졌|bigger|larger", text, re.I) else 0.7 if re.search(r"작게|줄여|줄이|작아|smaller", text, re.I) else 1.0


def colored(text: str) -> str | None:
    """The colour he wants the words in, "글자는 노란색으로"; what he says of the background in the next breath is not meant."""
    return next((value for names, value in COLORS.items() if re.search(rf"{LETTERS}[^,.]*?(?:{names})", text, re.I)), None)


def at_once(text: str) -> bool:
    """Whether size and colour are all of it, so that nothing has to be made anew: "글자 더 크게 해 줘"."""
    rest = re.sub(rf"{LETTERS}|{'|'.join(COLORS)}|크기|크게|키워|작게|줄여|조금|좀|더|많이|훨씬|너무|바꿔|하고|해|줘|줄래|주세요|[를을도은는로만으색고]|[\s.,!?~]", "", text, flags=re.I)
    return (sized(text) != 1.0 or colored(text) is not None) and not rest


def asked(looks: list[str]) -> str:
    """The wishes for the looks, as every hand gets them."""
    return "" if not looks else ("The person watching has asked for this while the songs play. It goes before everything said above about looks; where "
                                 "two contradict each other, the later one counts:\n" + "\n".join(f"- {text}" for text in looks))


# ------------------------------------------------------------------ Korean

def foreign(text: str) -> bool:
    return not HANGUL.search(text) and any(c.isalpha() for c in text)


async def translate(track: dict, song: dict, text: dict[int, str], start: int) -> AsyncIterator[tuple[int, str]]:
    """The Korean for every foreign line, first for those from line `start` on; the whole song in one go, so that it is of one piece."""
    wanted = [n for n in text if foreign(text[n])]
    wanted = [n for n in wanted if n >= start] + [n for n in wanted if n < start]
    if not wanted:
        return
    words = "\n".join(f"{n}|{line}" for n, line in text.items())
    file = TRANSLATED / f"{re.sub(r'[^\w-]', '_', track['id'])}-{hashlib.sha1(words.encode()).hexdigest()[:8]}.json"
    if file.is_file():
        known = {int(n): line for n, line in json.loads(file.read_text()).items()}
        for n in wanted:
            if n in known:
                yield n, known[n]
        return
    prompt = (f"The song: {json.dumps(song, ensure_ascii=False)}\n\n{words}\n\nIt is playing; the first number asked for is sung now. "
              f"Give the lines {', '.join(map(str, wanted))}, in this order.")
    t0, said, done = time.monotonic(), {}, {}
    async with contextlib.aclosing(_rows(prompt)) as rows:
        async for n, korean in rows:
            if n not in wanted or n in done:
                continue
            korean = said.setdefault(re.sub(r"\W", "", text[n].lower()), korean)  # what is sung again reads the same again
            done[n] = korean if HANGUL.search(korean) else ""
            if len(done) == 1:
                log.info("%s: first line in Korean after %.1fs", track["title"], time.monotonic() - t0)
            if done[n]:
                yield n, done[n]
    if len(done) == len(wanted):
        TRANSLATED.mkdir(exist_ok=True)
        file.write_text(json.dumps({n: line for n, line in done.items() if line}, ensure_ascii=False))
    log.info("%s: %d of %d lines in Korean in %.1fs", track["title"], len(done), len(wanted), time.monotonic() - t0)


async def _rows(prompt: str) -> AsyncIterator[tuple[int, str]]:
    """The rows of whichever translator says one first."""
    loop, heard = asyncio.get_running_loop(), asyncio.Queue()
    stops: dict[str, threading.Event] = {}
    line_up = sorted(TRANSLATORS, key=lambda m: models.line_up(m).index(m) > 0)  # the ones in trouble last
    spoken, chosen, silent = dict.fromkeys(TRANSLATORS, ""), None, 0

    def speak(model: str) -> None:
        def ask() -> None:
            try:
                models.stream_model(model, TRANSLATE, prompt, lambda part: loop.call_soon_threadsafe(heard.put_nowait, (model, part)), stops[model], 6000)
            except (models.Refused, models.Declined, OSError, http.client.HTTPException) as why:
                if not stops[model].is_set():
                    models.rest(model, why)
            with contextlib.suppress(RuntimeError):  # nobody is listening any more
                loop.call_soon_threadsafe(heard.put_nowait, (model, None))
        stops[model] = threading.Event()
        threading.Thread(target=ask, daemon=True).start()

    speak(line_up[0])
    try:
        while True:
            try:
                model, part = await asyncio.wait_for(heard.get(), None if chosen else RIVAL_S)
            except TimeoutError:
                model, part = "", ""
            if chosen and model != chosen:
                continue
            silent += part is None
            if not chosen and (part is None or not model) and len(stops) < len(line_up):
                speak(line_up[len(stops)])
            elif not chosen and silent == len(stops):
                return
            if not model:
                continue
            *rows, rest = (spoken[model] + ("\n" if part is None else part)).split("\n")
            spoken[model] = rest
            for row in rows:
                if m := re.match(r"\s*(\d+)\s*\|\s*(.+?)\s*$", row):
                    if not chosen:
                        chosen = model
                        for name, stop in stops.items():
                            if name != model:
                                stop.set()
                    yield int(m[1]), m[2]
            if part is None and chosen:
                return
    finally:
        for stop in stops.values():
            stop.set()
