"""What the boss's agent can do its work with. Everything that speaks of it reads this one list: the mind, which hands work over
(``answer.SYSTEM``), the agent itself (``for_agent``). A new means is a new entry in ``MEANS``; what
nobody can do yet stands in ``MISSING``.

Some of it shows the provider of the language model what is private. Such a means has ``allows``, the question he is asked before it
is used for the first time: it is off until he says yes, and he can switch it off again."""

from __future__ import annotations

import contextlib
import json
import os
import re
from dataclasses import dataclass
from pathlib import Path

PATH = Path(os.environ.get("VELODY_MEANS_FILE", Path.home() / ".config" / "velody" / "means.json"))


@dataclass(frozen=True)
class Means:
    name: str
    does: str  # what he can ask for, as the mind reads it
    how: str  # what the agent has to know to use it; "" for what only a job of its own does (``private``)
    title: str = ""  # its name when it is switched
    words: str = ""  # a pattern of the words that ask for it
    allows: str = ""  # the question that switches it on


MEANS = (
    Means("files", "컴퓨터의 파일과 폴더를 찾고, 읽고, 정리하고, 표로 만들기", "find_files로 찾고 bring으로 가져와 일하고, place로 놓고, move로 옮기고, delete로 버린다. 엑셀, 워드, 파워포인트, PDF는 python3의 openpyxl, docx, pptx, pypdf, reportlab, pandas로 다룬다."),
    Means("programs", "컴퓨터의 상태 보기, 계산하기, 코드 쓰기, 프로그램 다시 시작하기", "상태는 computer로 본다. 계산과 코드는 상자 안에서 한다. 컴퓨터에서 직접 돌려야 하는 짧은 명령은 command로 제안한다."),
    Means("web", "여러 단계를 거치는 웹 조사와 비교", "search_web으로 찾고 open_page로 읽는다. 중요한 사실은 두 곳에서 확인한다."),
    Means("documents", "문서, 보고서, 회의록, 표의 초안 쓰기", "보스가 한 일은 git_log와 rex_tab에서 찾는다. 최종 답에는 무엇을 어디에 두었는지 쉬운 말로 적는다."),
    Means("mac", "맥의 파일과 상태 보기, 맥과 파일 주고받기", "mac_look, mac_bring, mac_place. 맥이 꺼져 있거나 밖에 있으면 이어지지 않는다. 그러면 그렇다고 한다."),
    Means("rex", "렉스의 탭과 세션에 지시 전하기, 새로 만들기, 닫기", "rex_tabs, rex_tab, rex_screen으로 보고 tab_say, tab_close, tab_new로 제안한다."),
    Means("phone", "원격으로 이어진 안드로이드 폰의 앱을 열어 화면 확인하기(벨벳 폰은 허락을 묻지 않고, 다른 폰은 일마다 처음 한 번 버튼으로 허락받고, 보내기, 전화, 삭제, 결제처럼 되돌리기 어려운 것은 그때 다시 확인)", "phone으로 보고 누른다. command로 adb를 쓰지 않는다. device 없이 부르면 연결된 폰이 나온다. 허락을 묻는 것은 phone이 하니 먼저 묻지 말고 바로 부른다. 누를 곳은 화면에 적힌 좌표를 쓴다."),
    Means("send", "메일이나 보스의 텔레그램으로 보내기(보내기 직전에 보스가 버튼으로 확인)", "mail과 telegram으로 제안한다. 받는 사람과 내용을 다 갖춘 뒤에 한다."),
    Means("mail", "메일을 찾아 읽고 간추리기, 지우기(휴지통)와 보관함으로 옮기기(지메일은 스팸함도), 답장하기(바꾸는 것은 매번 버튼으로 확인)", "", "메일", r"(?:메일|편지함)(?!.*(?:보내|써\s*[줘주]|작성|주소))|답장", "메일을 읽게 할까요? 허용하시면 읽은 내용이 언어 모델 회사로 보내져요. 보내거나 지우는 것은 할 때마다 버튼으로 확인해요."),
    Means("calendar", "일정과 비는 시간을 보고 간추리기, 일정 넣고 고치고 지우기(바꾸는 것은 매번 버튼으로 확인)", "", "일정", r"일정(?!하)|캘린더|스케줄|비는\s*(?:시간|날)|빈\s*(?:시간|날)|약속|(?:회의|미팅|예약)(?!록)(?=.*(?:취소|지워|삭제|옮겨|미뤄|당겨|바꿔|변경|연기))", "일정을 읽게 할까요? 허용하시면 읽은 내용이 언어 모델 회사로 보내져요. 넣고 고치고 지우는 것은 할 때마다 버튼으로 확인해요."),
)
# What neither Velody nor the agent has any means for.
MISSING = ("휴대폰의 알람과 타이머", "정해진 시각에 깨우거나 알려 주기", "전화 걸기와 문자", "주문과 결제", "원격으로 이어지지 않은 휴대폰의 앱과 설정", "집 안 기기(불, 에어컨)")


def _settings() -> dict:
    with contextlib.suppress(OSError, ValueError):
        found = json.loads(PATH.read_text())
        return found if isinstance(found, dict) else {}
    return {}


def switched(name: str) -> Means | None:
    """The means of this name, when it is one he can switch."""
    return next((means for means in MEANS if means.name == name and means.allows), None)


def allowed(means: Means) -> bool:
    return not means.allows or _settings().get(means.name) is True


def allow(name: str, on: bool) -> None:
    PATH.parent.mkdir(parents=True, exist_ok=True)
    tmp = PATH.with_suffix(".tmp")
    tmp.write_text(json.dumps({**_settings(), name: on}, ensure_ascii=False))
    tmp.replace(PATH)


COMPANY = {"mail": "company_mail", "calendar": "company"}  # the same of his company


def switch(name: str, on: bool) -> None:
    """His own word. What he says of his mail and his calendars goes for those of his company, too."""
    allow(name, on)
    allow(COMPANY[name], on)


def reads_company(name: str = "calendar") -> bool:
    """Whether his company calendar (``company_calendar.py``) or mail (``company_read.py``) may be read. That he has put the address of the calendar on this
    machine, or has connected it, says so, until he says otherwise; that he has been asked about the others, and has not answered or has said no, is
    about those. For the mail he has to say yes, once for all of it or for this one."""
    said = _settings()
    return said.get("company_mail", said.get("mail")) is True if name == "mail" else said.get("company") is not False


def asked_before(name: str) -> bool:
    """Whether he has decided about it already, either way: he is not asked a second time by itself."""
    return name in _settings()


def private(order: str) -> Means | None:
    """What of his an order asks to have read that is shut to every other job."""
    return next((means for means in MEANS if means.words and re.search(means.words, order)), None)


def for_mind() -> str:
    return "; ".join(means.does for means in MEANS)


def missing() -> str:
    return ", ".join(MISSING)


def for_agent() -> str:
    lines = [f"- {means.does}: {means.how}" for means in MEANS if means.how]
    return "\n".join(lines) + (f"\n- 보스의 메일과 일정은 이 일에서 읽을 수 없다. 일정을 새로 넣는 것은 cal_add로, 메일 보내기는 mail로 제안할 수 있다. 읽어야 하거나 있던 것을 고치고 지우는 일은 따로 부탁해 달라고 한다."
                               " 최근 대화만으로 보스의 일정이나 메일에 무엇이 있는지 알지 못한다. 그래서 있다고, 없다고, 해 두었다고 말하지 않고, 보스의 일정이나 메일을 고치자고 제안하지 않는다."
                               f"\n- 아무도 할 수 없는 것: {missing()}. 했다고 하지 않는다.")
