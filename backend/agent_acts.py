"""What a job of the agent wants done outside its box. The job only proposes it. The proposal is frozen the moment it is made: every value is
checked, every file copied and hashed (``freeze``, called by the broker of the box). The gateway words the question from what is frozen
(``question``), and after his press does exactly that, once (``do``). Nothing the job writes about its proposal is shown to him as fact.

A kind of act is a pair of functions, ``freeze_<kind>`` and ``do_<kind>``, and its words in ``question``."""

from __future__ import annotations

import contextlib
import ctypes
import hashlib
import http.client
import json
import math
import os
import re
import shlex
import shutil
import smtplib
import ssl
import stat
import subprocess
import threading
import time
import tomllib
import unicodedata
import urllib.error
import urllib.request
import uuid
from datetime import datetime, timedelta
from email.message import EmailMessage
from pathlib import Path

import agent_explain
import agent_jobs
import agent_reach
import calendars
import company_read as cr
import mails
import means
import remote_phone
from agent_reach import HOME, UNSEEN_RE, Refused, in_home, line, told

FOLDERS = {"Documents": "문서", "Downloads": "다운로드", "Desktop": "바탕화면", "Pictures": "사진", "Music": "음악", "Videos": "동영상"}
OURS = Path("Documents/벨로디")  # new papers in here need no button
HERSELF = Path(__file__).resolve().parents[1]  # the code she runs from
# What is no paper might be run, or read as an order by some program: he sees all that stands in it.
PAPERS = {".txt", ".md", ".csv", ".tsv", ".xlsx", ".docx", ".pptx", ".pdf", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".mp3", ".m4a", ".wav", ".mp4", ".srt", ".ics", ".zip"}
ORDERS_RE = re.compile(r"(?i)^(?:agents?|claude|gemini|qwen|codex|skill|cursor|copilot|conventions|warp|makefile|cmakelists|requirements|constraints|readme\.agents?)\b.*\.(?:md|txt)$")  # what coding agents and builds take for their orders
FILES, MOVES, TEXT, SCRIPT, COMMAND = 40, 500, 3000, 8000, 400
# What a job that has read his mail or calendar may propose, and what of that needs what it has read (the marks of ``calendars``, the mails of ``mails``).
PRIVATE_ACTS = {"cal_add", "cal_change", "cal_delete", "mail", "mail_move"}
SEEN_ACTS = {"cal_change", "cal_delete", "mail_move"}
JOB_BYTES = 1 << 30  # what the proposals of one job may hold in all
MAIL_FILES = 20 << 20


# --------------------------------------------------------------- freezing

def _clean(value, what: str, limit: int, lines: bool = False, script: bool = False) -> str:
    """Text as he will see it: nothing in it that is invisible, turns the direction of writing or pushes the rest out of sight."""
    text = str(value or "").strip() if isinstance(value, (str, int)) else ""
    if not text:
        raise Refused(f"{what}: 비어 있다")
    if len(text) > limit:
        raise Refused(f"{what}: {limit}자까지만 된다. 보스가 다 읽고 정해야 한다")
    if UNSEEN_RE.search(text) or not all(c.isprintable() or lines and c == "\n" or script and c == "\t" for c in text) or re.search(r"[^\S\n]{41,}|\n{4,}" if script else r"[^\S\n]{4,}|\n{4,}", text):
        raise Refused(f"{what}: 보이지 않는 글자나 긴 빈칸이 들어 있다")
    return text


def _place(path) -> Path:
    """Where something of his is, or is to be: in his home, not hidden, by a name he can read. The folder it stands in is the true one."""
    asked = Path(agent_reach.as_his(_clean(path, "경로", 600)))
    if ".." in asked.parts or not asked.is_absolute() or asked.name in ("", "."):
        raise Refused(f"~/로 시작하는 온전한 경로로 쓴다: {path}")
    place = in_home(str(asked.parent)) / asked.name
    if place.parent == HOME and place.name in FOLDERS or place == HOME:
        raise Refused("그 폴더 자체는 다룰 수 없다")
    in_home(str(place)) if not place.is_symlink() else None
    if place.name.startswith(".") or agent_reach.secret_name(place.name):
        raise Refused("숨은 파일이나 비밀은 다룰 수 없다")
    if HERSELF in (place, *place.parents) or place in HERSELF.parents:  # half a change there, or the folder around it gone, breaks her at once
        raise Refused("벨로디가 지금 돌고 있는 자기 코드라 여기서 바꿀 수 없다. 만든 것은 ~/Documents/벨로디/에 놓고, 벨로디 앱을 고치는 일로 따로 부탁해 달라고 보스에게 말한다")
    return place


def _same_name(place: Path) -> Path:
    """The place as it is spelled on the disk. One name can be written in two ways that look the same (NFC, NFD): what is there in either is
    this very place, and what is new is written in the usual one."""
    at = HOME
    for part in place.relative_to(HOME).parts:
        if not os.path.lexists(at / part):
            usual = unicodedata.normalize("NFC", part)
            there = os.listdir(at) if at.is_dir() else []
            part = next((name for name in there if unicodedata.normalize("NFC", name) == usual), usual)
        at /= part
    return at


def _ours(place: Path) -> bool:
    return HOME / OURS in (place, *place.parents)


def _own(place: Path) -> bool:
    return place.relative_to(HOME).parts[0] in FOLDERS


def _paper(name: str) -> bool:
    return Path(name).suffix.lower() in PAPERS and not ORDERS_RE.match(name)


def _open_in(box: dict[str, Path], path) -> int:
    """A regular file of the box, by the path it has there; no link on the way is followed, whatever the job does meanwhile."""
    parts = Path(str(path)).parts
    top, rest = (parts[1], parts[2:]) if parts and parts[0] == "/" and len(parts) > 2 else ("work", parts)
    if top not in box or not rest or ".." in rest or rest[0].startswith("/"):  # `//etc/x` is a root of its own, and would be opened from there
        raise Refused(f"/work나 /in 안의 파일이어야 한다: {path}")
    at = os.open(box[top], os.O_RDONLY | os.O_DIRECTORY)
    try:
        for part in rest[:-1]:
            at, before = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=at), at
            os.close(before)
        found = os.open(rest[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=at)
    except OSError as exc:
        raise Refused(f"{path}: {exc.strerror}") from None
    finally:
        os.close(at)
    if not stat.S_ISREG(os.fstat(found).st_mode):
        os.close(found)
        raise Refused(f"{path}: 파일이 아니다")
    return found


def _copy(source: int, target: Path) -> dict:
    digest, size = hashlib.sha256(), 0
    room = JOB_BYTES - sum(path.stat().st_size for path in target.parent.parent.glob("*/file*"))
    with open(source, "rb") as reading, open(target, "xb") as writing:
        while piece := reading.read(1 << 20):
            digest.update(piece)
            size += len(piece)
            if size > room:
                raise Refused(f"한 일에서 내놓는 파일은 모두 합쳐 {_size(JOB_BYTES)}까지다")
            writing.write(piece)
    target.chmod(0o400)
    return {"size": size, "sha": digest.hexdigest()}


def _sha(path: Path) -> str:
    with open(path, "rb") as reading:
        return hashlib.file_digest(reading, "sha256").hexdigest()


def _state(place: Path) -> dict:
    """What stands at a place now, so that nothing else is touched after his press: all of it, however deep."""
    about = os.lstat(place)
    digest, files, size = hashlib.sha256(f"{about.st_dev} {about.st_ino} {about.st_mode}".encode()), 0, 0
    until = time.monotonic() + 120
    left = [place]
    while left:
        at = left.pop()
        here = os.lstat(at)
        digest.update(f"{at}\0{here.st_ino} {here.st_size} {here.st_mtime_ns}".encode("utf-8", "surrogateescape"))
        if stat.S_ISDIR(here.st_mode):
            left += sorted((Path(entry.path) for entry in os.scandir(at)), reverse=True)
        else:
            files, size = files + 1, size + here.st_size
        if time.monotonic() > until:
            raise Refused("너무 커서 다 세지 못했다. 더 작은 단위로 나눈다")
    return {"folder": stat.S_ISDIR(about.st_mode), "files": files, "size": size, "sha": digest.hexdigest()}


def _holds(place: Path) -> dict:
    """The files in a folder, for him to read before it is moved or thrown away. In ``OURS``, where jobs lay files without asking, all of them, with
    what stands in those that are text."""
    if not place.is_dir() or place.is_symlink():
        return {}
    found = sorted(Path(top, name) for top, _, names in os.walk(place) for name in names)
    if _ours(place) and len(found) > FILES:
        raise Refused(f"{told(place)}: 파일이 {FILES}개가 넘는 폴더는 여기서 통째로 옮길 수 없다. 나눠서 옮긴다")
    held = []
    for file in found[:FILES]:
        text = _text(file, file.name) if _ours(place) and file.is_file() and not file.is_symlink() else None
        held.append({"name": line(file.relative_to(place), 200), **({"text": text} if text is not None else {})})
    return {"holds": held, "more": len(found) - len(held)}


def _frozen_copy(box: dict[str, Path], path, name: str, folder: Path, n: int, shown: bool = True) -> dict:
    """A file of the box, copied for an act. ``is``: the file of his that it is a copy of, when it goes by another name;
    ``text``: all that stands in it, when it is text and ``shown`` to him."""
    file = {"file": f"file{n}", **_copy(_open_in(box, path), folder / f"file{n}")}
    if shown and (text := _text(folder / file["file"], name)) is not None:
        file["text"] = text
    brought = box["in"] / "files" if "in" in box else None
    for top, _, names in os.walk(brought) if brought is not None and file["size"] else ():
        for his in (Path(top) / one for one in names if one != name):
            if his.stat().st_size == file["size"] and _sha(his) == file["sha"]:
                file["is"] = str(HOME / his.relative_to(brought))
    return file


# How a paper that is no plain text begins. Anything else under such a name is text, or nothing that he should be told is a paper.
BEGINS = {".pdf": (b"%PDF-",), ".png": (b"\x89PNG",), ".jpg": (b"\xff\xd8\xff",), ".jpeg": (b"\xff\xd8\xff",), ".gif": (b"GIF8",), ".webp": (b"RIFF",), ".wav": (b"RIFF",), ".mp3": (b"ID3", b"\xff\xfb", b"\xff\xf3", b"\xff\xf2"),
          **dict.fromkeys((".xlsx", ".docx", ".pptx", ".zip"), (b"PK\x03\x04", b"PK\x05\x06")), **dict.fromkeys((".mp4", ".m4a"), (b"\0\0\0",))}


def _text(path: Path, name: str) -> str | None:
    """All that stands in a file, to the last sign; None for a picture, a sound or a document that begins as its name says."""
    with open(path, "rb") as reading:
        head = reading.read(8)
    if _paper(name) and head.startswith(BEGINS.get(Path(name).suffix.lower()) or ()):
        return None
    if path.stat().st_size > SCRIPT * 4:
        raise Refused(f"{name}: 글로 된 파일은 보스가 다 읽어야 해서 {SCRIPT}자까지만 된다. 더 긴 글은 ~/Documents/벨로디/에 놓는다")
    try:
        raw = path.read_bytes().decode()
    except UnicodeDecodeError:
        raise Refused(f"{name}: 보스가 읽을 수 있는 글이 아니고, 이름과 같은 종류의 문서도 아니다") from None
    raw = raw.removeprefix("\ufeff").replace("\r\n", "\n")
    text = _clean(raw, name, SCRIPT, lines=True, script=True)
    if text != raw.removesuffix("\n"):
        raise Refused(f"{name}: 앞이나 뒤에 빈칸이나 빈 줄이 붙어 있다")
    return text


def _attached(given, box, folder: Path, limit: int, shown: bool = False) -> list[dict]:
    files = []
    for n, path in enumerate(given or []):
        if n >= 10:
            raise Refused("파일은 열 개까지다")
        name = _clean(Path(str(path)).name, "파일 이름", 120)
        files.append({"name": name, **_frozen_copy(box, path, name, folder, n, shown=shown or not _paper(name))})
    if sum(file["size"] for file in files) > limit:
        raise Refused("파일이 너무 크다")
    return files


def freeze_place(given: dict, box: dict, folder: Path) -> dict:
    items = given.get("files")
    if not isinstance(items, list) or not 0 < len(items) <= FILES:
        raise Refused(f"files에 {{from, to}}를 {FILES}개까지 적는다")
    out, left = [], _left(folder)
    for n, item in enumerate(items):
        if not isinstance(item, dict):
            raise Refused("files의 모양이 틀렸다")
        place = _same_name(_place(item.get("to")))
        if place.is_symlink() or place.exists() and not place.is_file():
            raise Refused(f"{told(place)}: 폴더나 바로가기를 파일로 바꿀 수 없다")
        if str(place) in [other["to"] for other in out]:
            raise Refused("같은 곳이 두 번 나온다")
        ours = HOME / OURS in place.parents and _paper(place.name) and not place.exists()
        out.append({"to": str(place), **_frozen_copy(box, item.get("from"), place.name, folder, n, shown=not ours),
                    "over": {"size": place.stat().st_size, "sha": _sha(place)} if place.exists() else None, "left": unicodedata.normalize("NFC", str(place)) in left})
    return {"files": out}


def _left(folder: Path) -> set[str]:
    """The places that a job has cleared lately, or has asked to: what comes there now takes the place of something of his."""
    out = set()
    for path in folder.parents[2].glob("*/acts/*/act.json"):
        with contextlib.suppress(OSError, ValueError):
            act = json.loads(path.read_text())
            out.update(unicodedata.normalize("NFC", path) for path in [move["from"] for move in act.get("moves", ())] + [item["path"] for item in act.get("paths", ())])
    return out


def freeze_move(given: dict, box: dict, folder: Path) -> dict:
    items = given.get("moves")
    if not isinstance(items, list) or not 0 < len(items) <= MOVES:
        raise Refused(f"moves에 {{from, to}}를 {MOVES}개까지 적는다")
    out, left = [], _left(folder)
    for item in items:
        source, place = _place((item or {}).get("from")), _same_name(_place((item or {}).get("to")))
        if not _own(source) or not _own(place):
            raise Refused("문서, 다운로드, 바탕화면, 사진, 음악, 동영상 안에서만 옮길 수 있다")
        if not os.path.lexists(source):
            raise Refused(f"없다: {told(source)}")
        if os.path.lexists(place):
            raise Refused(f"그 자리에 이미 있다: {told(place)}")
        if source.name != place.name and (source.is_dir() or not _paper(place.name) or source.suffix.lower() != place.suffix.lower()):
            raise Refused(f"이렇게 이름을 바꿀 수는 없다: {place.name}")
        plain = (source.name == place.name and _paper(place.name) and source.is_file() and not source.is_symlink() and unicodedata.normalize("NFC", str(place)) not in left
                 and not _ours(source))  # what jobs have laid there without a press does not get further without one
        text = _text(source, source.name) if _ours(source) and source.is_file() and not source.is_symlink() else None
        out.append({"from": str(source), "to": str(place), "asks": not plain, "sha": _state(source)["sha"], **_holds(source), **({"text": text} if text is not None else {})})
    if sum(move["asks"] for move in out) > FILES:
        raise Refused(f"이름을 바꾸거나 문서가 아닌 것을 옮기는 일은 한 번에 {FILES}개까지다. 보스가 다 읽고 정해야 한다")
    return {"moves": out}


def freeze_delete(given: dict, box: dict, folder: Path) -> dict:
    paths = given.get("paths")
    if not isinstance(paths, list) or not 0 < len(paths) <= FILES:
        raise Refused(f"paths에 {FILES}개까지 적는다. 더 많으면 폴더째로 적는다")
    out = []
    for path in paths:
        place = _place(path)
        if not os.path.lexists(place):
            raise Refused(f"없다: {told(place)}")
        if any(place == Path(o["path"]) or Path(o["path"]) in place.parents or place in Path(o["path"]).parents for o in out):
            raise Refused("같은 것이 두 번 나온다")
        out.append({"path": str(place), **_state(place), **_holds(place)})
    return {"paths": out}


_ADDRESS_RE = re.compile(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)+")


def freeze_mail(given: dict, box: dict, folder: Path) -> dict:
    people = {}
    for key in ("to", "cc", "bcc"):
        named = given.get(key) or []
        people[key] = [named] if isinstance(named, str) else list(named) if isinstance(named, list) else []
        if not all(isinstance(one, str) and _ADDRESS_RE.fullmatch(one) for one in people[key]):
            raise Refused(f"{key}에는 메일 주소만 적는다")
    if not people["to"] or sum(map(len, people.values())) > 10:
        raise Refused("받는 사람은 한 명에서 열 명까지다")
    subject = _clean(given.get("subject"), "제목", 150)
    if "=?" in subject:
        raise Refused("제목: =?는 쓸 수 없다. 받는 쪽에서 다른 글자로 풀린다")
    account = _account(given, "from", mails.OWN if given.get("files") else mails.COMPANY)  # a connector takes no files: with them, Gmail
    if account == mails.COMPANY and given.get("files"):
        raise Refused("회사 메일에는 파일을 붙일 수 없다. 파일 없이 보내거나, 지메일에서 보내도 되는지 보스에게 말한다")
    return {"from": account, **people, "subject": subject, "body": _clean(given.get("body"), "내용", TEXT, lines=True), "files": _attached(given.get("files"), box, folder, MAIL_FILES)}


def _account(given: dict, key: str, unsaid: str = calendars.COMPANY) -> str:
    """Which of his two accounts; ``unsaid`` when nothing is said."""
    said = str(given.get(key) or unsaid).strip().lower()
    if said not in (calendars.COMPANY, calendars.OWN):
        raise Refused(f"{key}는 company(회사)나 google(구글, 지메일)이다")
    return said


def _within(at: datetime) -> None:
    if not datetime.now() - calendars.LATER < at < datetime.now() + calendars.LATER:
        raise Refused("일 년 안의 날짜인지 확인한다")


def _busy(account: str, begins: datetime, ends: datetime, keep: str = "") -> list[str] | None:
    """When something stands there already, for him to see before he presses; None when it was not looked at. Only the times are kept: the act lies on a disk."""
    allowed = means.reads_company() if account == calendars.COMPANY else means.allowed(means.switched("calendar"))
    if not allowed or not calendars.readable(account):
        return None
    try:
        return [one["time"] for one in calendars.busy(account, begins, ends, keep)][:5]
    except cr.Unread:
        return None


def freeze_cal_add(given: dict, box: dict, folder: Path) -> dict:
    account = _account(given, "calendar")
    begins, ends, whole = calendars.span(given, "일정")
    _within(begins)
    what = {"account": account, "title": _clean(given.get("title"), "일정 제목", 150), "place": _clean(given.get("place"), "장소", 120) if given.get("place") else "",
            "start": calendars.stamp(begins), "end": calendars.stamp(ends), "whole": whole}
    return what | {"busy": _busy(account, begins, ends)}


def _entry(given: dict) -> tuple[dict, dict, datetime, datetime, bool]:
    """The entry a mark names, and when it is now, as the job read it."""
    found = calendars.entry(given.get("id"))
    event = found["event"]
    begins, ends = calendars.at_of(event, "start"), calendars.at_of(event, "end")
    if begins is None or ends is None:
        raise Refused("그 일정의 시각을 읽을 수 없어서 바꿀 수 없다")
    return found, event, begins, ends, event.get("isAllDay") is True


def freeze_cal_change(given: dict, box: dict, folder: Path) -> dict:
    found, event, begins, ends, whole = _entry(given)
    if event.get("isOrganizer") is False:
        raise Refused("보스가 만든 일정이 아니라서 고칠 수 없다. 초대한 사람이 바꿔야 한다고 말한다")
    changes = {}
    if given.get("title"):
        changes["title"] = _clean(given["title"], "일정 제목", 150)
    if given.get("place"):
        changes["place"] = _clean(given["place"], "장소", 120)
    if given.get("start") or given.get("end"):
        stamp = (lambda at: f"{at:%Y-%m-%d}") if whole else calendars.stamp
        start = given.get("start") or stamp(begins)
        if given.get("end"):
            end = given["end"]
        elif whole and "T" in str(start):  # a day that becomes an hour
            end = calendars.stamp(calendars.when(start, "일정의 시작") + timedelta(hours=1))
        else:  # it stays as long as it was
            end = stamp(calendars.when(start, "일정의 시작") + (ends - begins))
        then, until, day = calendars.span({"start": start, "end": end}, "일정")
        _within(then)
        changes |= {"start": calendars.stamp(then), "end": calendars.stamp(until), **({"whole": day} if day != whole else {})}
    if not changes:
        raise Refused("바꿀 것이 없다. title, start, end, place 가운데 바꿀 것을 적는다")
    busy = _busy(found["account"], *(calendars.when(changes[key], "시각") for key in ("start", "end")), keep=found["id"]) if "start" in changes else None
    return {"account": found["account"], "key": found["id"], "title": calendars.told(event), "at": calendars.told_at(begins, ends, whole), "changes": changes,
            "people": len(event.get("attendees") or ()), "recurring": bool(event.get("recurring")), "busy": busy}


def freeze_cal_delete(given: dict, box: dict, folder: Path) -> dict:
    found, event, begins, ends, whole = _entry(given)
    return {"account": found["account"], "key": found["id"], "title": calendars.told(event), "at": calendars.told_at(begins, ends, whole),
            "people": len(event.get("attendees") or ()), "mine": event.get("isOrganizer") is not False, "recurring": bool(event.get("recurring"))}


def freeze_mail_move(given: dict, box: dict, folder: Path) -> dict:
    ids, to = given.get("ids"), str(given.get("to") or "")
    if not isinstance(ids, list) or not 0 < len(ids) <= mails.MOST:
        raise Refused(f"ids에 옮길 메일의 id를 {mails.MOST}개까지 적는다")
    if to not in mails.FOLDER:
        raise Refused("to는 trash(휴지통, 지우기), archive(보관함), spam(스팸함) 가운데 하나다")
    found = [mails.seen(one) for one in dict.fromkeys(str(one) for one in ids)]
    mails.movable([one["id"] for one in found], to)
    return {"to": to, "mails": found}


def freeze_telegram(given: dict, box: dict, folder: Path) -> dict:
    return {"body": _clean(given.get("text"), "내용", TEXT, lines=True), "files": _attached(given.get("files"), box, folder, 45 << 20)}


def freeze_command(given: dict, box: dict, folder: Path) -> dict:
    command = _clean(given.get("command"), "명령", COMMAND)
    if re.search(r"[^\x20-\x7e가-힣ㄱ-ㅎㅏ-ㅣ]", command):
        raise Refused("명령에는 영문자, 한글, 보통 기호만 쓴다")
    # Only words that say what they are: nothing that the shell makes something else of, and no program that has others run something outside.
    if re.search(r"[*?\[\]{}$`\\]", command):
        raise Refused("명령에는 *, ?, [ ], { }, $, `, \\를 쓸 수 없다. 적힌 그대로가 하는 일이어야 한다")
    try:
        words = shlex.split(command)
    except ValueError:
        raise Refused("명령의 따옴표가 맞지 않는다") from None
    if re.search(r"(?:^|[;|&(]\s*|(?<!\w)(?:-c|sudo|env|exec|nohup|time|xargs)\s+)(?:\S*/)?(?:tmux|screen|systemd-run|at|batch|crontab|busctl|gdbus|dbus-send|docker\s+(?:run|exec|create))(?:\s|$)", " ".join(words)):
        raise Refused("다른 프로그램에게 시켜서 돌리는 명령은 쓸 수 없다")
    if re.search(r"velody/(?:jobs|work)|velody-jobs|/proc\b|/work/|/in/|" + "|".join(FOLDERS), f"{command} {' '.join(words)}"):
        raise Refused("명령은 상자 안이나 문서, 다운로드 같은 폴더의 파일을 쓸 수 없다. 그 파일은 상자 안으로 가져와 다루고 place, move, delete로 바꾼다")
    if given.get("where", "here") not in ("here", "mac"):
        raise Refused("where는 here나 mac이다")
    return {"command": command, "where": given.get("where", "here")}


def freeze_mac_place(given: dict, box: dict, folder: Path) -> dict:
    to = _clean(given.get("to"), "경로", 300)
    agent_reach.mac_path(to)
    return {"to": "~/" + re.sub(r"^(?:~|/Users/[^/]+)/", "", to), "files": _attached([given.get("from")], box, folder, 1 << 30, shown=True)}


def _words(value, what: str, limit: int) -> str:
    """Words for a tab: a program there takes a line that begins with a sign for a command or a file."""
    text = _clean(value, what, limit)
    if not text[0].isalnum():
        raise Refused(f"{what}: 글자나 숫자로 시작해야 한다")
    return text


def _tab(block) -> dict:
    found = next((tab for tab in agent_reach.tabs() if tab["block"] == block), None)
    if found is None:
        raise Refused("그런 탭이 없다. rex_tabs로 먼저 찾는다")
    return {key: found[key] for key in ("block", "session_id", "program")} | {key: line(found[key]) for key in ("session", "tab", "title")}  # whoever has named it: a name must not look like a question


# The programs that take what is typed at them as words. In any other it may run as a command: at once in a shell or over ssh, and in a program that does
# not read what is typed when the shell behind it does.
AGENTS = {"omp", "claude", "codex", "opencode", "gemini", "agy", "pi"}


def freeze_tab_say(given: dict, box: dict, folder: Path) -> dict:
    tab = _tab(given.get("block"))
    if tab["program"] not in AGENTS:
        raise Refused("그 탭에는 omp 같은 에이전트가 떠 있지 않아서, 거기에 쓰는 말이 명령이 될 수 있다. 명령은 command로 제안한다")
    return {"tab": tab, "body": _words(given.get("text"), "전할 말", 600)}


def freeze_tab_close(given: dict, box: dict, folder: Path) -> dict:
    return {"tab": _tab(given.get("block"))}


def freeze_tab_new(given: dict, box: dict, folder: Path) -> dict:
    return {"name": _words(given.get("name"), "이름", 40), "body": _words(given["text"], "시킬 일", 600) if given.get("text") else ""}


def freeze_web(given: dict, box: dict, folder: Path) -> dict:
    """Asked by the broker, not by the job: whether a job that has read his files may use the web."""
    return {"what": "페이지" if given.get("what") == "open_page" else "검색", "body": _clean(given.get("text"), "찾을 말", 500), **{key: given[key] for key in ("searches", "pages", "more")}}


def freeze_choose(given: dict, box: dict, folder: Path) -> dict:
    """A decision that is his, put to him as choices (``Actions._outside``). It changes nothing: the job is told which one he pressed."""
    options = given.get("options")
    if not isinstance(options, list) or not 2 <= len(options) <= 4:
        raise Refused("options에는 고를 것을 두 개에서 네 개까지 적는다")
    options = [_clean(option, "고를 것", 40) for option in options]
    if len(set(options)) < len(options):
        raise Refused("options에 같은 것이 두 번 있다")
    return {"question": _clean(given.get("question"), "물음", 200), "options": options}


def freeze_phone_use(given: dict, box: dict, folder: Path) -> dict:
    """Asked by the broker, not by the job, once for a job and a phone: whether it may look at it and touch it."""
    serial = remote_phone.named(given.get("device"))
    return {"device": serial, "name": remote_phone.connected().get(serial, "")}


def freeze_phone_step(given: dict, box: dict, folder: Path) -> dict:
    """Asked by the broker, not by the job: a step on a phone that is put to him by itself. What it touches is read from the phone."""
    serial, one = remote_phone.named(given.get("device")), remote_phone.step(given.get("step") or {})
    return {"device": serial, "name": remote_phone.connected().get(serial, ""), "step": one, "touches": remote_phone.judge(serial, one)}


KINDS = {name.removeprefix("freeze_"): make for name, make in list(globals().items()) if name.startswith("freeze_")}


def _programs(act: dict) -> list[tuple[str, str]]:
    """(name, text) of what is a program's in this act. He is not shown it but told what it does (``question``); such files are marked ``code``."""
    if act["kind"] == "command":
        return [("command", act["command"])]
    found = []
    for item in [*act.get("files", ()), *(move for move in act.get("moves", ()) if move["asks"])]:
        name = act["to"] if act["kind"] == "mac_place" else item.get("to") or item["name"]  # what it becomes
        for file in item.get("holds") or [item]:
            becomes = Path(name if file is item else file["name"]).name
            if "text" in file and not _paper(becomes):
                file["code"] = True
                found.append((becomes, file["text"]))
    return found


def freeze(kind: str, given: dict, box: dict[str, Path], folder: Path, read: list[str] = ()) -> dict:
    """The proposal as it will be shown and done; ``folder`` is a new one that the box never sees, ``read`` what the job has read of his. ``Refused`` tells the job what is wrong with it."""
    if kind not in KINDS or not isinstance(given, dict):
        raise Refused(f"그런 일은 없다: {kind}")
    with _FREEZING:
        return _freeze(kind, given, box, folder, read)


_FREEZING = threading.Lock()  # one after the other: each has to know how much room the one before has taken, and which places it has cleared


def _freeze(kind: str, given: dict, box: dict[str, Path], folder: Path, read: list[str]) -> dict:
    folder.mkdir(parents=True, mode=0o700)
    try:
        act = {"id": uuid.uuid4().hex, "kind": kind, "at": time.time(), "read": list(read), **KINDS[kind](given, box, folder)}
        if code := _programs(act):
            act["about"] = agent_explain.explain("맥" if act.get("where") == "mac" else "컴퓨터", code)
        (folder / "act.part").write_text(json.dumps(act, ensure_ascii=False))
        (folder / "act.part").rename(folder / "act.json")
        return act
    except BaseException:
        shutil.rmtree(folder, ignore_errors=True)
        raise


# ------------------------------------------------------------- his question

def _size(size: int) -> str:
    return next(f"{size / unit:.1f}{name}" for unit, name in ((1e9, "GB"), (1e6, "MB"), (1e3, "KB"), (1, "B")) if size >= unit or unit == 1)


def _named(path: str) -> str:
    """A path the way he knows it: 문서/보고서/표.csv."""
    parts = Path(path).relative_to(HOME).parts
    return "/".join([FOLDERS.get(parts[0], parts[0]) if len(parts) > 1 else f"홈/{parts[0]}", *parts[1:]])


def _is(file: dict) -> str:
    return f", '{_named(file['is'])}'의 사본" if file.get("is") else ""


READS = SCRIPT  # characters of files that he is given to read before he presses, when they stay with him: one whole file


def _texts(files: list[tuple[str, dict]], room: float = math.inf) -> str:
    """What stands in files that are asked about, and of which it cannot be seen here. A text is shown whole or, past ``room`` characters in all, named as too long.
    What a program's is left out: he has been told what it does."""
    files = [(f"{name}/{held['name']}", held) for name, file in files for held in file.get("holds", ())] + [(name, file) for name, file in files if "holds" not in file]
    shown, long, unseen = "", [], []
    for name, file in files:
        if "code" in file:
            continue
        if "text" not in file:
            unseen.append(name)
        elif len(file["text"]) > room:
            long.append(f"{name} ({len(file['text']):,}자)")
        else:
            room -= len(file["text"])
            shown += f"\n{name}에 적힌 것 전부:\n{file['text']}"
    return shown + (f"\n길어서 여기에 싣지 않은 파일: {', '.join(long)}" if long else "") + (f"\n내용을 여기서 볼 수 없는 파일: {', '.join(unseen)}" if unseen else "")


def _inside(items: list[tuple[str, dict]]) -> str:
    """The files in the folders among them."""
    return "".join(f"\n{name} 폴더에 든 파일: {', '.join(held['name'] for held in item['holds']) or '없음'}" + (f" 외 {item['more']:,}개" if item["more"] else "") for name, item in items if "holds" in item)


def _files(files: list[dict]) -> str:
    return (f"\n붙이는 파일 {len(files)}개: " + ", ".join(f"{file['name']} ({_size(file['size'])}{_is(file)})" for file in files) + _texts([(file["name"], file) for file in files])) if files else ""


def _read(act: dict) -> str:
    """What of his the job has read: any of it can stand in what goes out, changed as it may be."""
    read = dict.fromkeys("실행한 작업의 결과" if one.startswith("명령의 결과: ") else one for one in act.get("read", ()))  # the line it came from is not for him
    names = [line(_named(str(HOME / one[2:])) if one.startswith("~/") else re.sub(r"~/(\w+)", lambda at: FOLDERS.get(at[1], at[0]), one), 120) for one in read]
    return f"\n이 일이 읽은 것: {', '.join(names[:12])}" + (f" 외 {len(names) - 12}개" if len(names) > 12 else "") if names else ""


def _taken(busy: list[str] | None) -> str:
    """What he should know of the time of an entry before he presses: what stands there already."""
    if busy is None:
        return "\n그 시간에 다른 일정이 있는지는 확인하지 못했어요."
    return f"\n그 시간에 이미 일정이 {len(busy)}개 있어요: {', '.join(busy)}" if busy else ""


def question(act: dict) -> tuple[str, str, str] | None:
    """(what is shown, the button, what is said), all of it from what is frozen; None when it needs no press: a new paper in ``OURS``, or
    papers that keep their names and only go to another of his folders, where nothing of his has just been. What is a program's is told in
    plain words first (``agent_explain``), never shown."""
    asks = _asks(act)
    if asks is None or not (about := act.get("about")):
        return asks
    text, label, aloud = asks
    return f"{about}\n{text}", label, f"{about} {aloud}"


def _asks(act: dict) -> tuple[str, str, str] | None:
    kind = act["kind"]
    if kind == "place":
        over = [file for file in act["files"] if file["over"] or file["left"]]
        strange = [file for file in act["files"] if file not in over and not (HOME / OURS in Path(file["to"]).parents and _paper(Path(file["to"]).name))]
        if not over and not strange:
            return None
        text = f"파일 {len(over)}개를 새 내용으로 바꿀까요? 전 것은 따로 남아 있어요: " + ", ".join(_named(file["to"]) + _is(file) for file in over) if over else ""
        text += ("\n" if over and strange else "") + (f"새 파일 {len(strange)}개를 여기에 놓을까요? " + ", ".join(_named(file["to"]) + _is(file) for file in strange) if strange else "") + _texts([(_named(file["to"]), file) for file in over + strange], READS)
        return text, "바꾸기" if over else "놓기", f"파일 {len(over) + len(strange)}개를 {'바꿀까요' if over else '놓을까요'}?"
    if kind == "move":
        asked = [move for move in act["moves"] if move["asks"]]
        if not asked:
            return None
        named = [(_named(move["from"]), move) for move in asked]
        rest = f"\n그 밖에 {len(act['moves']) - len(asked)}개는 이름 그대로 옮겨요." if len(asked) < len(act["moves"]) else ""
        return (f"{len(asked)}개를 옮기거나 이름을 바꿀까요?" + "".join(f"\n{_named(move['from'])} → {_named(move['to'])}" for move in asked) + rest + _inside(named) + _texts(named, READS),
                "옮기기", f"{len(asked)}개를 옮기거나 이름을 바꿀까요?")
    if kind == "delete":
        names = ", ".join(f"{_named(p['path'])}{' 폴더 전체' if p['folder'] else ''} (파일 {p['files']:,}개, {_size(p['size'])})" if p["folder"] else f"{_named(p['path'])} ({_size(p['size'])})" for p in act["paths"])
        count = sum(p["files"] for p in act["paths"])
        return f"파일 {count:,}개, {_size(sum(p['size'] for p in act['paths']))}를 휴지통에 버릴까요? {names}{_inside([(_named(p['path']), p) for p in act['paths']])}", "휴지통에 버리기", f"파일 {count:,}개를 휴지통에 버릴까요?"
    if kind == "mail":
        people = ", ".join(act["to"]) + (f", 참조 {', '.join(act['cc'])}" if act["cc"] else "") + (f", 숨은 참조 {', '.join(act['bcc'])}" if act["bcc"] else "")
        sender = mails.ADDRESS[act["from"]]
        return (f"{people}에게 메일을 보낼까요?\n보내는 계정: {sender}\n제목: {act['subject']}{_files(act['files'])}{_read(act)}\n내용: {act['body']}", "메일 보내기",
                f"{sender}로 {len(act['to']) + len(act['cc']) + len(act['bcc'])}명에게 메일을 보낼까요? 받는 사람과 내용은 화면에 있어요.")
    if kind == "mail_move":
        word = {"trash": "휴지통에 버릴까요?", "archive": "보관함으로 옮길까요?", "spam": "스팸함으로 옮길까요?"}[act["to"]]
        count = len(act["mails"])
        rows = "".join(f"\n{mails.ADDRESS[mails.account_of(one['id'])]} · {line(one['from'], 50)} · {line(one['subject'], 80)} · {one['at']}" for one in act["mails"])
        return f"메일 {count}통을 {word}{rows}", {"trash": "휴지통에 버리기", "archive": "보관하기", "spam": "스팸으로 옮기기"}[act["to"]], f"메일 {count}통을 {word} 어느 메일인지는 화면에 있어요."
    if kind == "cal_add":
        place = f"\n장소: {act['place']}" if act["place"] else ""
        when = calendars.told_at(calendars.when(act["start"], "시작"), calendars.when(act["end"], "끝"), act["whole"])
        name = calendars.TITLE[act["account"]]
        return f"{name}에 넣을까요?\n{act['title']}\n{when}{place}{_taken(act['busy'])}", "일정 넣기", f"{name}에 넣을까요? {when}{'이에요' if (ord(when[-1]) - 0xAC00) % 28 else '예요'}. 내용은 화면에 있어요."
    if kind == "cal_change":
        changes, rows = act["changes"], []
        if "start" in changes:
            rows.append("시간: " + calendars.told_at(calendars.when(changes["start"], "시작"), calendars.when(changes["end"], "끝"), changes.get("whole", "T" not in changes["start"])))
        rows += [f"{word}: {changes[key]}" for key, word in (("title", "제목"), ("place", "장소")) if key in changes]
        note = (f"\n참석자 {act['people']}명에게 변경 알림이 가요." if act["people"] else "") + ("\n반복 일정 가운데 이번 것만 바뀌어요." if act["recurring"] else "")
        return (f"{calendars.TITLE[act['account']]}을 고칠까요?\n지금: {act['title']}, {act['at']}\n바꿀 것\n" + "\n".join(rows) + note + _taken(act["busy"]), "일정 고치기",
                "일정을 고칠까요? 무엇이 바뀌는지는 화면에 있어요.")
    if kind == "cal_delete":
        note = "\n반복 일정 가운데 이번 것만 지워져요." if act["recurring"] else ""
        if not act["mine"]:
            note += "\n보스가 만든 일정이 아니라서 내 일정에서 지워져요."
        elif act["people"]:
            note += f"\n참석자 {act['people']}명에게 취소 알림이 가요."
        return f"{calendars.TITLE[act['account']]}에서 지울까요?\n{act['title']}, {act['at']}{note}", "일정 지우기", "이 일정을 지울까요? 어느 일정인지는 화면에 있어요."
    if kind == "telegram":
        return f"보스의 텔레그램으로 보낼까요?{_files(act['files'])}{_read(act)}\n내용: {act['body']}", "텔레그램 보내기", "보스의 텔레그램으로 보낼까요? 내용은 화면에 있어요."
    if kind == "web":
        asks = "그 사이 보스의 것을 더 읽었어요. 인터넷에서 계속 찾아볼까요?" if act["more"] else "보스의 파일이나 탭을 읽은 일이에요. 이제 인터넷에서도 찾아볼까요?"
        return (f"{asks} 검색 {act['searches']}번, 페이지 {act['pages']}쪽까지예요. 찾는 말에 읽은 내용이 섞일 수 있고, 어느 페이지를 여는지로도 조금은 새어 나갈 수 있어요.{_read(act)}\n첫 {act['what']}: {act['body']}", "찾아보기",
                "보스의 파일이나 탭을 읽은 일인데 인터넷에서도 찾아볼까요? 읽은 것과 처음 찾을 말은 화면에 있어요.")
    if kind == "command":
        asks = f"{'맥에서' if act['where'] == 'mac' else '컴퓨터에서'} 이 작업을 해도 될까요?"
        if "about" not in act:  # frozen by a job that began before it was explained
            asks += " 무엇을 하는 작업인지 설명이 없으니, 모르시면 누르지 마세요."
        return asks, "실행하기", asks
    if kind == "phone_use":
        name = f"'{act['name'] or act['device']}' 폰"
        return (f"{name}({act['device']})을 원격으로 조작해 확인해도 될까요? 이 일에서는 지금 한 번만 물어요. 화면의 글과 사진은 언어 모델 회사로 보내져요. 보내기, 전화, 삭제, 결제처럼 되돌리기 어려운 것은 그때 다시 물을게요.",
                "허락", f"{name}을 원격으로 조작해도 될까요?")
    if kind == "phone_step":
        return _phone_step(act)
    if kind == "mac_place":
        return f"맥의 {act['to']}에 파일을 놓을까요?{_files(act['files'])}", "맥에 놓기", "맥에 파일을 놓을까요?"
    if kind == "tab_new":
        return f"'{act['name']}' 탭을 새로 만들까요?" + (f"\n시킬 일: {act['body']}" if act["body"] else ""), "탭 만들기", f"'{act['name']}' 탭을 새로 만들까요?"
    tab = "'" + " / ".join(filter(None, (act["tab"]["session"], act["tab"]["tab"]))) + "' 탭" + (f"({act['tab']['title']})" if act["tab"]["title"] else "")
    if kind == "tab_say":
        return f"{tab}에 이렇게 전할까요?\n{act['body']}", "전하기", f"'{act['tab']['tab']}' 탭에 전할까요? 전할 말은 화면에 있어요."
    return f"{tab}을 닫을까요? 거기서 돌던 일도 끝나요.", "탭 닫기", f"'{act['tab']['tab']}' 탭을 닫을까요?"


def _phone_step(act: dict) -> tuple[str, str, str]:
    name, one, touches = f"'{act['name'] or act['device']}' 폰", act["step"], act["touches"]
    if one["do"] == "text":
        asks, label = "비밀번호 칸일 수 있는 곳에 글을 넣을까요?", "넣기"
    elif one["do"] == "scroll":
        asks, label = "전화 화면을 쓸어 넘길까요? 전화를 받거나 끊게 될 수 있어요.", "넘기기"
    elif touches["label"]:
        asks, label = f"'{touches['label']}'을(를) 누를까요?", "누르기"
    else:
        asks, label = f"이름이 적혀 있지 않은 곳(가로 {one['x']}, 세로 {one['y']})을 누를까요? 무슨 일이 일어날지 화면의 글만으로는 알 수 없어요.", "누르기"
    rows = [f"{name}에서 {asks}", f"넣을 글: {one['text']}" if one["do"] == "text" else "", f"앱: {touches['app']}" if touches["app"] else "", f"입력해 둔 글: {' / '.join(touches['typed'])}" if touches["typed"] else "",
            f"화면에 적힌 것: {' · '.join(touches['shows'])}" if touches["shows"] else ""]
    return "\n".join(filter(None, rows)), label, f"{name}에서 {asks} 내용은 화면에 있어요."


# ---------------------------------------------------------------- doing it

class Changed(Exception):
    """What he has agreed to is not what is there any more; nothing was done."""


class Short(str):
    """What is said of an act that did less than it was asked to. ``note`` says how much less (``agent_jobs.settle``)."""

    note = "partly"


class Nothing(Short):
    note = "not done"


class Unclear(Short):
    note = "unsure"


class Unsure(Exception):
    """It was sent off, and no answer says whether it was done."""


NOBODY_KNOWS = "실패했다는 답이 왔거나 답이 오지 않았다. 됐는지 확인하지 못했다. 다시 하지 말고, 보스에게 직접 확인해 달라고 한다"


def _sure(what, *given):
    """What goes to an account of his through a connector. A refusal that comes before anything is asked is "not done"; else nobody knows."""
    try:
        return what(*given)
    except cr.Unread as exc:
        if exc.undone:  # his quota or sign-in can end after it has been asked, too: that alone does not say that nothing was done
            raise Changed(str(exc)) from None
        raise Unsure(NOBODY_KNOWS) from None


def _frozen(file: dict, folder: Path) -> Path:
    path = folder / file["file"]
    if path.stat().st_size != file["size"] or _sha(path) != file["sha"]:
        raise Changed("준비해 둔 파일이 달라졌다")
    return path


def _rename_new(source: Path, place: Path) -> None:
    """Rename that never replaces anything (RENAME_NOREPLACE)."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.renameat2(-100, os.fsencode(source), -100, os.fsencode(place), 1):
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), str(place))


def do_place(act: dict, folder: Path, before: Path) -> str:
    for file in act["files"]:  # all of them are looked at before the first is touched
        place = _place(file["to"])
        there = {"size": place.stat().st_size, "sha": _sha(place)} if place.is_file() and not place.is_symlink() else None
        if there != file["over"] or os.path.lexists(place) and there is None or str(place) != file["to"]:
            raise Changed(f"{told(place)}: 그 사이 달라졌다")
        _frozen(file, folder)
    for file in act["files"]:
        place = Path(file["to"])
        place.parent.mkdir(parents=True, exist_ok=True)
        fresh = place.with_name(f".velody-{act['id']}")  # not after the name of the file, which may leave no room for more
        try:
            shutil.copyfile(folder / file["file"], fresh)
            if file["over"]:
                # By the act (its number in the job) and by its own path: an act before may have replaced the same file, and a path put into one name can be another file's, or too long.
                kept = before / folder.name / place.relative_to(HOME)
                before.mkdir(parents=True, exist_ok=True, mode=0o700)
                kept.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(place, kept)
                shutil.copymode(place, fresh)
                os.replace(fresh, place)
            else:
                _rename_new(fresh, place)
        finally:
            fresh.unlink(missing_ok=True)
    return "놓았다: " + ", ".join(told(Path(file["to"])) for file in act["files"])


def do_move(act: dict, folder: Path, before: Path) -> str:
    done = []
    for move in act["moves"]:
        source, place = _place(move["from"]), _place(move["to"])
        try:
            if (str(source), str(place)) != (move["from"], move["to"]) or _state(source)["sha"] != move["sha"]:
                raise OSError(0, "그 사이 달라졌다")
            place.parent.mkdir(parents=True, exist_ok=True)
            _rename_new(source, place)
        except OSError as exc:
            return (Short if done else Nothing)(f"{len(done)}개를 옮기고 멈췄다. {told(source)}: {exc.strerror}")
        done.append(f"{told(source)} -> {told(place)}")
    return f"{len(done)}개를 옮겼다:\n" + "\n".join(done[:100])


def do_delete(act: dict, folder: Path, before: Path) -> str:
    for item in act["paths"]:
        place = _place(item["path"])
        if str(place) != item["path"] or not os.path.lexists(place) or _state(place) != {key: item[key] for key in ("folder", "files", "size", "sha")}:
            raise Changed(f"{told(place)}: 그 사이 달라졌다")
    subprocess.run(["gio", "trash", "--", *(item["path"] for item in act["paths"])], stdin=subprocess.DEVNULL, check=True, capture_output=True, text=True, timeout=600)
    return "휴지통으로 옮겼다: " + ", ".join(told(Path(item["path"])) for item in act["paths"])


def _login_env(*names: str) -> dict[str, str]:
    """What his login shell sets and a service does not know."""
    out = subprocess.run(["bash", "-lc", 'for n in "$@"; do printf "%s\\0" "${!n}"; done', "-", *names], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=20).stdout
    return dict(zip(names, out.split("\0")))


def do_cal_add(act: dict, folder: Path, before: Path) -> str:
    _sure(calendars.put, act["account"], {key: act[key] for key in ("title", "place", "start", "end", "whole")})
    when = calendars.told_at(calendars.when(act["start"], "시작"), calendars.when(act["end"], "끝"), act["whole"])
    return f"{calendars.TITLE[act['account']]}에 넣었다: {act['title']}, {when}"


def do_cal_change(act: dict, folder: Path, before: Path) -> str:
    _sure(calendars.change, act["account"], act["key"], act["changes"])
    return f"{calendars.TITLE[act['account']]}을 고쳤다: {act['title']}"


def do_cal_delete(act: dict, folder: Path, before: Path) -> str:
    _sure(calendars.rid, act["account"], act["key"])
    return f"{calendars.TITLE[act['account']]}에서 지웠다: {act['title']}, {act['at']}"


def do_mail_move(act: dict, folder: Path, before: Path) -> str:
    missed = _sure(mails.move, [one["id"] for one in act["mails"]], act["to"])
    moved = len(act["mails"]) - missed
    said = f"메일 {moved}통을 {mails.FOLDER[act['to']]}으로 옮겼다"
    return (Short if moved else Nothing)(f"{said}. {missed}통은 옮기지 못했다") if missed else said


class _Gmail(smtplib.SMTP):
    handed = False  # the mail itself is on its way: without an answer nobody knows whether it has gone

    def send(self, s):
        self.handed = self.handed or isinstance(s, bytes)  # commands are text, the mail is bytes
        super().send(s)


def do_mail(act: dict, folder: Path, before: Path) -> str:
    if not act["files"]:
        _sure(mails.send, act["from"], act["to"], act["cc"], act["bcc"], act["subject"], act["body"])
        return "보냈다"
    env = _login_env("CLAUDE_SMTP_USER", "CLAUDE_SMTP_PASSWORD")  # a connector takes no files: from his Gmail by the line it has sent by so far
    mail = EmailMessage()
    mail["From"], mail["To"], mail["Subject"], mail["Message-ID"] = env["CLAUDE_SMTP_USER"], ", ".join(act["to"]), act["subject"], f"<{act['id']}@velody>"
    if act["cc"]:
        mail["Cc"] = ", ".join(act["cc"])
    mail.set_content(act["body"])
    for file in act["files"]:
        mail.add_attachment(_frozen(file, folder).read_bytes(), maintype="application", subtype="octet-stream", filename=file["name"])
    server = _Gmail("smtp.gmail.com", 587, timeout=60)
    try:
        server.starttls(context=ssl.create_default_context())
        server.login(env["CLAUDE_SMTP_USER"], env["CLAUDE_SMTP_PASSWORD"])
        try:
            refused = server.send_message(mail, to_addrs=[*act["to"], *act["cc"], *act["bcc"]])
        except OSError as exc:  # smtplib's own errors are such, too
            if not server.handed or isinstance(exc, smtplib.SMTPResponseException) and exc.smtp_code > 0:  # nothing has gone, or it has said no
                raise
            raise Unsure(NOBODY_KNOWS) from None
    finally:
        with contextlib.suppress(OSError):
            server.quit()  # what becomes of the goodbye changes nothing of whether the mail has gone
        server.close()
    return Short(f"보냈다. 받지 않은 주소: {', '.join(refused)}") if refused else "보냈다"


def do_telegram(act: dict, folder: Path, before: Path) -> str:
    home = HOME / ".config/codex/telegram"
    token = re.search(r"TELEGRAM_BOT_TOKEN=[\"']?([^\"'\s]+)", (home / "token.env").read_text())[1]
    profiles = tomllib.loads((home / "profiles.toml").read_text())
    chat = profiles["profiles"][profiles["default_profile"]]["chat_id"]
    for method, file in [("sendMessage", None), *(("sendDocument", file) for file in act["files"])]:
        edge = uuid.uuid4().hex
        fields = {"chat_id": str(chat), **({} if file else {"text": act["body"]})}
        body = b"".join(f'--{edge}\r\nContent-Disposition: form-data; name="{key}"\r\n\r\n{value}\r\n'.encode() for key, value in fields.items())
        if file:
            name = file["name"].replace('"', "'")
            body += f'--{edge}\r\nContent-Disposition: form-data; name="document"; filename="{name}"\r\nContent-Type: application/octet-stream\r\n\r\n'.encode() + _frozen(file, folder).read_bytes() + b"\r\n"
        try:
            with urllib.request.urlopen(urllib.request.Request(f"https://api.telegram.org/bot{token}/{method}", body + f"--{edge}--\r\n".encode(), {"Content-Type": f"multipart/form-data; boundary={edge}"}), timeout=120):
                pass
        except (OSError, http.client.HTTPException) as exc:  # no word of it goes on: the address holds the token
            if isinstance(exc, urllib.error.HTTPError) and exc.code < 500:  # it has said no
                raise RuntimeError(f"telegram: {type(exc).__name__}") from None
            raise Unsure(NOBODY_KNOWS) from None
    return "보냈다"


def do_command(act: dict, folder: Path, before: Path) -> str:
    """The line that was explained to him, as it stood then. What lies in the boxes of the jobs, and in his folders, where they may lay new files without a
    press, is out of its reach: it can run nothing he was not shown."""
    if act["where"] == "mac":
        done = agent_reach.mac(act["command"], 600)
    else:
        shut = [folder.parents[3], *([agent_jobs.RUN] if agent_jobs.RUN.is_dir() else []), *(HOME / name for name in FOLDERS if (HOME / name).is_dir())]  # the state of all jobs, and his folders
        # The files of a box can be had through its processes, too; only a line that does nothing but end some sees them.
        own = [] if re.fullmatch(r"(?:kill|pkill|killall)(?: [\w.:/=-]+)+", act["command"]) else ["--unshare-pid", "--proc", "/proc"]
        done = subprocess.run(["bwrap", "--dev-bind", "/", "/", *own, *(arg for place in shut for arg in ("--tmpfs", str(place), "--remount-ro", str(place))), "--chdir", str(HOME), "--die-with-parent", "bash", "-lc", act["command"]], capture_output=True, timeout=600, stdin=subprocess.DEVNULL)
    said = (done.stdout + done.stderr).decode("utf-8", "replace").strip()
    ended = f"끝났다(코드 {done.returncode}). {said[-6000:]}"
    return Unclear(ended) if done.returncode else ended  # a command that failed may have done part of what it does


def do_mac_place(act: dict, folder: Path, before: Path) -> str:
    lost = "맥에 닿지 않았거나 도중에 줄이 끊겼다. 파일이 놓였는지 모른다. 반만 놓였을 수도 있다. 다시 하지 말고, 보스에게 맥에서 확인해 달라고 한다"
    with open(_frozen(act["files"][0], folder), "rb") as source:
        try:
            done = agent_reach.mac(f"set -C; echo began; cat > {agent_reach.mac_path(act['to'])}", 900, stdin=source)
        except subprocess.TimeoutExpired:
            raise Unsure(lost) from None
    if done.returncode == 255 and done.stdout.startswith(b"began"):  # ssh's own: the line broke. Without that word the Mac was never reached
        raise Unsure(lost)
    if done.returncode:
        raise Changed("맥에 닿지 않거나 그 자리에 이미 파일이 있다")
    return "맥에 놓았다"


def do_web(act: dict, folder: Path, before: Path) -> str:
    return "찾아봐도 된다"


def do_phone_use(act: dict, folder: Path, before: Path) -> str:
    return "조작해도 된다"


def do_phone_step(act: dict, folder: Path, before: Path) -> str:
    remote_phone.reach(act["device"])
    if remote_phone.judge(act["device"], act["step"]) != act["touches"]:
        raise Changed("그사이 폰의 화면이 바뀌었다. 화면을 다시 본다")
    try:
        remote_phone.perform(act["device"], act["step"])
    except agent_reach.Refused:
        raise Unsure("폰에 보냈는데 답이 없다. 됐는지 화면을 보고 확인한다") from None
    return "폰에서 했다"


def _same_tab(was: dict) -> None:
    """The tab he was asked about, with the same program in it: what it was told or is closed for may be gone, and a shell be left."""
    if "program" not in was:  # frozen before the program in a tab was looked at
        raise Changed("벨로디가 새 버전으로 바뀌기 전에 물은 것이라 하지 않았다. 다시 제안한다")
    now = _tab(was["block"])
    if (now["session_id"], now["program"]) != (was["session_id"], was["program"]):
        raise Changed("탭이 달라졌다")


def do_tab_say(act: dict, folder: Path, before: Path) -> str:
    _same_tab(act["tab"])
    agent_reach.rex("send", "-s", act["tab"]["session_id"], "-b", act["tab"]["block"], "--submit", "--", act["body"])
    return "전했다"


def do_tab_close(act: dict, folder: Path, before: Path) -> str:
    _same_tab(act["tab"])
    agent_reach.rex("block", "close", "-s", act["tab"]["session_id"], act["tab"]["block"])
    return "닫았다"


def do_tab_new(act: dict, folder: Path, before: Path) -> str:
    agent_reach.rex("session", "new", act["name"], *(["--keep-open", "--", "omp", act["body"]] if act["body"] else []))
    return "만들었다"


# One act at a time changes his files: of two on one file both would say they are done, and one text would be gone.
_CHANGING = threading.Lock()


def do(act: dict, folder: Path, before: Path) -> str:
    """Do a frozen act; ``before`` keeps what it replaces."""
    with _CHANGING if act["kind"] in ("place", "move", "delete") else contextlib.nullcontext():
        return globals()[f"do_{act['kind']}"](act, folder, before)
