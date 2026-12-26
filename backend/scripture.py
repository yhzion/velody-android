"""The passage and the hymn that are announced in a service, as they are spoken: "요한복음 삼 장 십육 절", "시편 23편 말씀", "찬송가 405장".

The words of a passage come from a file and never from a model. It is the 개역한글판 of 1961 (``FROM``), whose copyright has ended in Korea; a church that reads the
개역개정판 hears slightly other words, so the card names its version."""

from __future__ import annotations

import json
import logging
import os
import re
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

log = logging.getLogger("velody.scripture")

PATH = Path(os.environ.get("VELODY_BIBLE", Path.home() / ".local/share/velody/bible-krv.json"))  # tools/senses/bible.py puts it there
FROM = "개역한글"
MOST = 12  # verses on one card
HYMNS = 645  # so many are in the 새찬송가

BOOKS = [names.split() for names in """
창세기 창|출애굽기 출|레위기 레|민수기 민|신명기 신|여호수아 수|사사기 삿|룻기 룻|사무엘상 삼상|사무엘하 삼하|열왕기상 왕상|열왕기하 왕하|역대상 대상 역대기상|역대하 대하 역대기하|에스라 스|느헤미야 느|에스더 에|욥기 욥|시편 시
잠언 잠|전도서 전|아가 아가서|이사야 사 이사야서|예레미야 렘 예레미야서|예레미야애가 애 애가|에스겔 겔 에스겔서|다니엘 단 다니엘서|호세아 호 호세아서|요엘 욜 요엘서|아모스 암 아모스서|오바댜 옵 오바댜서|요나 욘 요나서|미가 미 미가서|나훔 나 나훔서
하박국 합 하박국서|스바냐 습 스바냐서|학개 학 학개서|스가랴 슥 스가랴서|말라기 말 말라기서|마태복음 마|마가복음 막|누가복음 눅|요한복음 요|사도행전 행|로마서 롬|고린도전서 고전|고린도후서 고후|갈라디아서 갈|에베소서 엡|빌립보서 빌|골로새서 골
데살로니가전서 살전|데살로니가후서 살후|디모데전서 딤전|디모데후서 딤후|디도서 딛|빌레몬서 몬|히브리서 히|야고보서 약|베드로전서 벧전|베드로후서 벧후|요한일서 요일 요한1서|요한이서 요이 요한2서|요한삼서 요삼 요한3서|유다서 유|요한계시록 계 계시록
""".replace("\n", "|").strip("|").split("|")]
NUMBER_OF = {name: n for n, names in enumerate(BOOKS, 1) for name in names}
ONE_CHAPTER = {31, 57, 63, 64, 65}  # "유다서 3절"

_DIGITS = {c: n for n, c in enumerate("영일이삼사오육칠팔구")} | {"공": 0, "륙": 6}
_NUM = r"(?:\d{1,3}|[일이삼사오육륙칠팔구십백]+)"
# Only whole names are heard: "사 장" or "아가 이 절" is anything but Isaiah. The recogniser writes them with or without spaces: "고린도 전서", "요한 계시록".
_BOOK = "|".join(re.sub(r"(?<=[가-힣])(?=[가-힣])", r"\\s?", re.escape(name)) for name in sorted((n for n in NUMBER_OF if len(n) > 1 and not re.fullmatch(r"[가-힣][상하전후일이삼]", n)), key=len, reverse=True))
_TO = r"(?:부터|에서|[-~–])"
_PLACE = re.compile(rf"(?P<book>{_BOOK})(?:서)?(?:\s*(?:말씀|의|은|는))?\s*(?:제\s*)?(?:(?P<chapter>{_NUM})\s*[장편](?:\s*(?:말씀|의))?\s*,?)?"
                    rf"(?:\s*(?P<first>{_NUM})\s*절?\s*(?:{_TO}|에서부터)\s*(?:(?P<till>{_NUM})\s*장\s*)?(?P<last>{_NUM})\s*절|\s*(?P<one>{_NUM})\s*절(?:\s*(?P<on>이하|부터))?)?")
_HYMN = re.compile(rf"(?:(?:새\s?)?찬송가?|찬양)\s*(?:은|는|을|를)?\s*(?:제\s*)?(?P<n>\d{{1,3}}|[일이삼사오육륙칠팔구십백]+)\s*장")
_BARE_HYMN = re.compile(rf"(?P<n>\d{{1,3}}|[일이삼사오육륙칠팔구십백]+)\s*장\s*(?:을|를)?\s*(?:함께\s*|다\s*같이\s*)?(?:찬송|찬양|부르)")


def number(spoken: str) -> int:
    """"이십삼" is 23, "백오" 105, "사공오" 405."""
    if spoken.isdigit():
        return int(spoken)
    if not re.search("[십백]", spoken):
        return int("".join(str(_DIGITS[c]) for c in spoken))
    total, digit = 0, 0
    for c in spoken:
        if c in "십백":
            total += (digit or 1) * (10 if c == "십" else 100)
            digit = 0
        else:
            digit = _DIGITS[c]
    return total + digit


@dataclass(frozen=True)
class Passage:
    book: int
    chapter: int
    first: int = 1
    last: int | None = None  # None: to the end of the chapter

    @property
    def name(self) -> str:
        book = BOOKS[self.book - 1][0]
        chapter = f"{self.chapter}{'편' if self.book == 19 else '장'}"
        if self.first == 1 and self.last is None:
            return f"{book} {chapter}"
        return f"{book} {chapter} {self.first}{'절' if self.last == self.first else f'-{self.last}절' if self.last else '절부터'}"


@lru_cache(1)
def _bible() -> dict[str, list[str]]:
    """"43:3" -> its verses. Empty when the file is not there: then no passage is shown, and nothing is made up."""
    try:
        return json.loads(PATH.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        log.warning("no Bible at %s: %s", PATH, exc)
        return {}


def passages(text: str) -> list[Passage]:
    """The passages that ``text`` names, as far as they exist."""
    found: list[Passage] = []
    for m in _PLACE.finditer(text):
        book = NUMBER_OF.get(re.sub(r"\s", "", m["book"]))
        if book is None or not (m["chapter"] or book in ONE_CHAPTER and (m["one"] or m["first"])):
            continue
        chapter = number(m["chapter"]) if m["chapter"] else 1
        first = number(m["first"] or m["one"]) if m["first"] or m["one"] else 1
        last = number(m["last"]) if m["last"] and not m["till"] else first if m["one"] and not m["on"] else None
        verses = len(_bible().get(f"{book}:{chapter}", ()))
        if not 1 <= first <= verses or last is not None and last < first:
            continue
        one = Passage(book, chapter, first, last if last is None else min(last, verses))
        if one not in found:
            found.append(one)
    return found


def verses(passage: Passage) -> list[tuple[int, str]]:
    """Its verses, each with its number; at most ``MOST``."""
    all_of_it = _bible().get(f"{passage.book}:{passage.chapter}", [])
    last = min(passage.last or len(all_of_it), len(all_of_it))
    return [(n, all_of_it[n - 1]) for n in range(passage.first, last + 1)][:MOST]


def hymn(text: str, worship: bool = False) -> int | None:
    """The number of the hymn that is announced in ``text``. In ``worship`` "310장 부르시겠습니다" is one as well."""
    for m in (*_HYMN.finditer(text), *(_BARE_HYMN.finditer(text) if worship else ())):
        if 1 <= (n := number(m["n"])) <= HYMNS:
            return n
    return None
