"""The services she reads for him, as he sees them in the settings of the app: which there are, how each of them stands, what he can do about it, and what
of it he lets her read.

The app shows what it is given here and knows no service by its name, so another one is one more entry in ``CONNECTORS``. One he signs in to is a module
that offers what ``microsoft`` does: ``begin``, ``finish``, ``forget``. The ``state`` it gives the browser begins with its id and a dot, and it sends the
browser back to ``msauth://io.github.yhzion.velody/`` with any path.

A touch in the settings is his own (``Actions.on_control``). Neither the mind nor a page has any way to it; his words go through ``means.switch``."""

from __future__ import annotations

import time
from dataclasses import dataclass
from datetime import datetime
from types import ModuleType
from typing import Callable

import company
import company_read
import means
import microsoft
from company_read import AWAY, GONE, HERE, SIGNED_OUT, SPENT, Unread

READS = "읽기만 해요. 메일을 보내거나 일정을 고치지 않아요. 읽은 내용은 {}대답을 만들려고 고르신 언어 모델 회사로 보내져요."
CHANGES = "메일을 보내고 지우고 옮기고, 일정을 넣고 고치고 지우는 것은 할 때마다 버튼으로 확인한 뒤에만 해요. 읽은 내용은 {}대답을 만들려고 고르신 언어 모델 회사로 보내져요."
AGAIN = "다시 확인"
AGAIN_S = 5.0  # what does not work is looked at again when he opens the settings, but not at every touch there


@dataclass(frozen=True)
class Connector:
    id: str
    name: str
    by: str  # by which way it is read
    about: str  # what he has to know before he signs in or switches it on: that is his consent to it
    card: Callable[[str], dict]  # how it stands for this phone
    reads: ModuleType  # what reads it
    signs_in: ModuleType | None = None


def _official(device: str) -> dict:
    state, missing, waits = microsoft.state(), [_title(name) for name in microsoft.missing()], microsoft.waits(device)
    shut = missing or [_title(name) for name in microsoft.SCOPES] if state in ("on", "admin") else []
    signed = state == "on" or bool(missing)
    note = {"unregistered": NO_APP, "expired": "로그인이 끝났거나 취소됐어요. 다시 로그인하면 이어서 읽어요."}.get(state, "")
    if missing or state == "admin":
        note = f"{'과 '.join(shut)}은 회사 관리자의 승인을 기다려요. 한 번만 승인하면 돼요. " + ("승인되면 다시 로그인하지 않아도 켜져요." if signed else "승인이 끝나면 연결을 다시 눌러 주세요.")
    elif waits and note != NO_APP:  # the page may tell him to wait for the administrator, and never send him back
        note = "로그인을 마치면 여기에 나와요. ‘승인 필요’라는 화면이 나왔다면 회사 관리자의 승인을 기다리는 중이에요. 승인이 끝나면 연결을 다시 눌러 주세요."
    return {"state": "on" if state == "on" else "unknown" if state in ("unregistered", "off") else "off", "account": microsoft.account(), "note": note,
            "status": {"unregistered": "준비 전", "off": "연결 안 됨", "admin": "승인 필요", "on": "일부 사용 중" if missing else "사용 중", "expired": "로그인 풀림"}[state],
            "connect": "승인 요청하기" if missing else {"off": "연결", "admin": "연결", "expired": "다시 로그인"}.get(state, ""),
            "disconnect": "연결 끊기" if signed or state == "expired" else "", "again": "승인됐는지 확인" if missing else "",
            "share": f"{APPROVE}\n\n{microsoft.admin_link()}" if missing or state == "admin" or waits and state != "unregistered" else ""}


NO_APP = "회사 앱이 아직 등록되지 않았어요. 등록이 끝나면 여기에서 연결할 수 있어요."
APPROVE = ("제가 쓰는 비서 앱 '벨로디'가 제 회사 메일과 일정을 읽을 수 있게 승인해 주세요. 읽기 권한이고, 로그인한 사람 본인의 메일과 일정만 볼 수 있어요. "
           "회사 관리자 계정으로 아래 링크를 열고 '수락'을 누르시면 돼요. 누른 뒤에 페이지를 열 수 없다고 나와도 승인은 끝난 거예요.")


def _through_claude(device: str) -> dict:
    last = company_read.state()
    status, note = {
        "on": ("사용 중", ""),
        "": ("확인 안 됨", "연결을 아직 확인하지 못했어요."),
        SIGNED_OUT: ("로그인 풀림", "컴퓨터에서 Claude 로그인이 풀렸어요. 컴퓨터에서 다시 로그인하면 이어서 읽어요."),
        GONE: ("연결 안 됨", "Claude에 Microsoft 365가 연결되어 있지 않아요. claude.ai의 커넥터 설정에서 연결하면 읽을 수 있어요."),
        SPENT: ("사용량 다 씀", "Claude 사용량을 다 써서 지금은 읽지 못해요." + (f" {company_read.moment(last['until'])}에 다시 쓸 수 있어요." if last.get("until", 0.0) > time.time() else "")),
        AWAY: ("닿지 않음", "지금은 회사 계정에 닿지 못했어요. 잠시 뒤에 다시 읽어 볼게요."),
    }[last["state"]]
    return {"state": "on" if last["state"] == "on" else "off" if last["state"] else "unknown", "status": status, "note": note, "read": _ago(last.get("read", 0.0)), "again": AGAIN if note else ""}


CONNECTORS = (
    Connector("microsoft", "회사 메일과 일정", "Microsoft 365", READS.format("") + " 보내기와 고치기는 Claude를 통해서만 해요. 로그인은 마이크로소프트 화면에서 하고, 비밀번호는 벨로디에게 오지 않아요.", _official, microsoft, microsoft),
    Connector("company", "회사 메일과 일정", "Microsoft 365, Claude를 통해", CHANGES.format("보스의 Claude를 거쳐 오고, ") + " 읽고 바꿀 때마다 Claude 사용량을 조금 써요.", _through_claude, company_read),
)


def answer(device: str, data: dict) -> tuple[str, dict]:
    """What the phone is told when he has opened the list or touched something there: the kind of the message, and what is in it."""
    kind, trouble = data["type"], ""
    id = str(data.get("state") or "").partition(".")[0] if kind == "signed_in" else data.get("id")  # the browser says only which sign-in it was
    one = next((one for one in CONNECTORS if one.id == id), None)
    try:
        if kind == "connectors":
            _look()
        elif kind == "set_connector" and data.get("name") in means.COMPANY and isinstance(data.get("on"), bool):
            means.allow(means.COMPANY[data["name"]], data["on"])
        elif one is not None and one.signs_in is not None:
            if kind == "connect":
                return "sign_in", {"id": one.id, "url": one.signs_in.begin(device)}
            if kind == "disconnect":
                one.signs_in.forget()
            if kind == "signed_in":
                one.signs_in.finish(device, data)
                _his_yes()
    except Unread as exc:
        trouble = str(exc)
    return "connectors", {"items": cards(device, one, trouble)}


def _his_yes() -> None:
    """That he signs in there says yes to what is read there, as soon as it can be. What he has decided himself stays as it is, and it is no yes to another way."""
    for name, consent in means.COMPANY.items():
        if microsoft.reads(name) and not means.asked_before(consent):
            means.allow(consent, True)


def _look() -> None:
    """He wants to know how everything stands now."""
    if (last := microsoft.missing()):
        microsoft.check(again=True)
        _his_yes()
    if last or any(company.way(name) is not microsoft for name in means.COMPANY):
        before = company_read.state()
        company_read.look(again=before["state"] != "on" and time.time() - before.get("at", 0.0) > AGAIN_S)


def cards(device: str, about: Connector | None = None, trouble: str = "") -> list[dict]:
    """Each thing that can be read has one switch, at the way it is read by now. ``trouble``: why what he has just done with ``about`` did not work."""
    ways = {name: company.way(name) or company_read for name in means.COMPANY}
    rests = all(microsoft.reads(name) for name in means.COMPANY)
    empty = dict.fromkeys(("account", "note", "read", "connect", "disconnect", "again", "share"), "")
    return [{**empty, "id": one.id, "name": one.name, "by": one.by, "about": one.about, "trouble": trouble if one is about else "", **(RESTS if rests and one.reads is company_read else one.card(device)),
             "reads": [{"id": name, "title": _title(name), "on": means.reads_company(name)} for name, way in ways.items() if way is one.reads]} for one in CONNECTORS]


RESTS = {"state": "unknown", "status": "쉬는 중", "note": "회사 계정에 직접 로그인되어 있어서 Claude 사용량을 쓰지 않아요."}


def _title(name: str) -> str:
    return means.switched(name).title


def _ago(at: float) -> str:
    """When something was last read there."""
    if not at:
        return "아직 읽은 적이 없어요"
    when, now = datetime.fromtimestamp(at, HERE), datetime.now(HERE)
    minutes = int((now - when).total_seconds() / 60)
    if minutes < 60:
        return "방금 읽었어요" if minutes < 1 else f"{minutes}분 전에 읽었어요"
    hour = f"{'오전' if when.hour < 12 else '오후'} {when.hour % 12 or 12}시" + (f" {when.minute}분" if when.minute else "")
    return f"{({0: '오늘', 1: '어제'}).get((now.date() - when.date()).days, f'{when.month}월 {when.day}일')} {hour}에 읽었어요"
