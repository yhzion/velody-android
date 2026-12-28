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

READS = "Read only. Velody cannot send email or edit events here. The content goes to your selected model provider to prepare replies."
CHANGES = "Sending, deleting or moving email and creating, editing or deleting events require separate confirmation each time. Content passes through Claude to your selected model provider to prepare replies."
AGAIN = "Check again"
TOLD_S = 60.0  # so long the reason why a sign-in failed stays: the app asks for the list again as soon as its browser closes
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
    note = {"unregistered": microsoft.NO_APP, "expired": "Sign in again to resume reading."}.get(state, "")
    if missing or state == "admin":
        note = f"Admin approval pending for {', '.join(shut)}. One approval is enough. " + ("Access resumes automatically after approval." if signed else "Select Connect after approval.")
    elif waits and state != "unregistered":  # the page may tell him to wait for the administrator, and never send him back
        note = "Your account will appear after sign-in. If you saw an approval request, you are waiting for admin approval. Then select Connect again."
    return {"state": "on" if state == "on" else "unknown" if state in ("unregistered", "off") else "off", "account": microsoft.account(), "note": note,
            "status": {"unregistered": "Not set up", "off": "Not connected", "admin": "Approval required", "on": "Partially active" if missing else "Active", "expired": "Signed out"}[state],
            "connect": "Request approval" if missing else {"off": "Connect", "admin": "Connect", "expired": "Sign in again"}.get(state, ""),
            "disconnect": "Disconnect" if signed or state == "expired" else "", "again": "Check approval" if missing else "",
            "share": f"{APPROVE}\n\n{microsoft.admin_link()}" if missing or state == "admin" or waits and state != "unregistered" else ""}


APPROVE = ("제가 쓰는 비서 앱 '벨로디'가 제 회사 메일과 일정을 읽을 수 있게 승인해 주세요. 읽기 권한이고, 로그인한 사람 본인의 메일과 일정만 볼 수 있어요. "
           "회사 관리자 계정으로 아래 링크를 열고 '수락'을 누르시면 돼요. 누른 뒤에 페이지를 열 수 없다고 나와도 승인은 끝난 거예요.")


def _through_claude(device: str) -> dict:
    last = company_read.state()
    status, note = {
        "on": ("Active", ""),
        "": ("Not checked", "Connection not verified yet."),
        SIGNED_OUT: ("Signed out", "Sign in again to Claude on your computer to resume reading."),
        GONE: ("Not connected", "Connect Microsoft 365 in the connector settings at claude.ai."),
        SPENT: ("Usage limit reached", "Claude usage limit reached."),
        AWAY: ("Unreachable", "Cannot reach your work account. Velody will retry shortly."),
    }[last["state"]]
    if last["state"] == SPENT and last.get("until", 0.0) > time.time():
        note += f" Try again at {_moment(last['until'])}."
    return {"state": "on" if last["state"] == "on" else "off" if last["state"] else "unknown", "status": status, "note": note, "read": _ago(last.get("read", 0.0)), "again": AGAIN if note else ""}


CONNECTORS = (
    Connector("microsoft", "Work email and calendar", "Microsoft 365", READS + " Changes go through Claude only. Sign in with Microsoft. Velody never receives your password.", _official, microsoft, microsoft),
    Connector("company", "Work email and calendar", "Microsoft 365 via Claude", CHANGES + " Each read or change uses some of your Claude allowance.", _through_claude, company_read),
)


_told: dict[str, tuple[Connector, str, float]] = {}  # by phone: what its last sign-in failed at, and until when that is shown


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
                _told.pop(device, None)
                return "sign_in", {"id": one.id, "url": one.signs_in.begin(device)}
            if kind == "disconnect":
                one.signs_in.forget()
            if kind == "signed_in":
                one.signs_in.finish(device, data)
                _his_yes()
    except microsoft.NotSignedIn as exc:
        trouble = exc.label
    except Unread:
        trouble = "Could not update the connection. Try again."
    if kind != "connectors":
        _told.pop(device, None)
        if kind == "signed_in" and one is not None and trouble:
            _told[device] = one, trouble, time.monotonic() + TOLD_S
    elif not trouble and (last := _told.get(device)) and time.monotonic() < last[2]:
        one, trouble, _ = last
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


RESTS = {"state": "unknown", "status": "On standby", "note": "Direct access is active and uses no Claude allowance."}


def _title(name: str) -> str:
    return {"mail": "email", "calendar": "calendar"}[name]


def _moment(at: float) -> str:
    when = datetime.fromtimestamp(at, HERE)
    year = "" if when.year == datetime.now(HERE).year else f" {when.year},"
    return f"{when:%b} {when.day},{year} {when.hour % 12 or 12}:{when:%M %p}"


def _ago(at: float) -> str:
    """When something was last read there."""
    if not at:
        return "Not read yet"
    minutes = int((time.time() - at) / 60)
    if minutes < 60:
        return "Just read" if minutes < 1 else f"Last read {minutes} min ago"
    return f"Last read {_moment(at)}"
