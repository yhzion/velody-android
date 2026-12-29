"""A phone that a job of the agent looks at and touches over adb, for ``agent_box.Broker`` and ``agent_acts``. He lets a job at a phone once
(``phone_use``), and at one of ``STANDING`` he has let every job beforehand; after that it goes on without asking. A step that may send, call, delete or pay, or of which the screen does not say what it
does, is put to him again (``phone_step``). That is judged by what stands on the screen of the phone, never by what the job says of it, and
there are only the steps below: no line of a shell, no file of the computer that is written over."""

from __future__ import annotations

import ipaddress
import os
import re
import shlex
import shutil
import subprocess
import time
import xml.etree.ElementTree as ET
from pathlib import Path

from agent_reach import Refused, line

ADB = os.environ.get("VELODY_ADB") or shutil.which("adb") or str(Path.home() / "Android/Sdk/platform-tools/adb")
SETTLE_S = 1.5  # so long a screen is given to change after a step, before it is read
KEYS = {"back": "KEYCODE_BACK", "home": "KEYCODE_HOME", "recents": "KEYCODE_APP_SWITCH", "wake": "KEYCODE_WAKEUP"}  # none that sends, calls or hangs up
_SERIAL_RE = re.compile(r"[A-Za-z0-9][\w.:-]{0,63}", re.A)
_PACKAGE_RE = re.compile(r"[A-Za-z]\w*(\.\w+)+", re.A)
_BOUNDS_RE = re.compile(r"\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]")
STANDING = {"VELVET"}  # by the model adb tells: phones he has said no job is to ask him about (#382, his Velvet)
_TAILNET = ipaddress.IPv4Network("100.64.0.0/10")
_NEAR = (*map(ipaddress.IPv4Network, ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8")), _TAILNET)
SHORT = 40  # a button says what it does in a few words; what is longer is something to read, a message for instance, unless it is named a button
# What is hard to take back, and other words for it.
_RISKY_RE = re.compile(
    r"보내|보냄|보낼|전송|발송|전달|공유|업로드|통화|전화(?!번호)|발신|수신(?!함|자)|받기|걸기|삭제|지우|지울|지움|제거|휴지통|비우기|초기화|결제|결재|지불|납부|구매|구입|주문|구독|송금|입금|출금|이체|충전|기부|후원"
    r"|게시(?!판)|올리기|설치|탈퇴|해지|로그아웃|차단|나가기|참여|수락|승인|동의|신청|제출|예약"
    r"|\b(?:send(?:ing)?|submit(?:ting)?|share|sharing|forward(?:ing)?|upload(?:ing)?|call(?:ing)?|dial(?:l?ing)?|answer(?:ing)?|accept(?:ing)?|delet(?:e|ing)|remov(?:e|ing)|trash|discard(?:ing)?|eras(?:e|ing)|clear(?:ing)?|wip(?:e|ing)|reset(?:ting)?"
    r"|pay(?:ing|ments?)?|buy(?:ing)?|purchas(?:e|ing)|order(?:ing)?|check(?:ing)? ?out|transfer(?:ring)?|withdraw(?:al|ing)?|deposit(?:ing)?|donat(?:e|ing)|(?:un)?subscrib(?:e|ing)|cancel (?:subscription|membership|booking|plan|order|reservation)"
    r"|post(?:ing)?|publish(?:ing)?|(?:un)?install(?:ing)?|sign(?:ing)? ?(?:out|up)|log(?:ging)? ?out|block(?:ing)?|leav(?:e|ing)|join(?:ing)?|agree(?:ing)?|confirm(?:ing)?|reserv(?:e|ing))\b",
    re.I,
)
# The yes of a box that asks: what it does stands above it, not on it.
_YES_RE = re.compile(r"(?:확인|계속|허용|진행|계속 ?진행)(?:하기|합니다)?|예|네|ok|okay|yes|allow|continue|proceed", re.I)
# A way out or about, which the title beside it does not name.
_WAY_RE = re.compile(r"back|navigate up|close|more(?: options)?|menu|open navigation drawer|search(?: \w+)?|뒤로(?: 가기)?|위로(?: 이동)?|닫기|(?:옵션 )?더보기|메뉴|검색", re.I)
# Where a swipe may answer a call, in the app's name or in what stands there.
_RINGING_RE = re.compile(r"incallui|telecom|\banswer\b|\baccept\b|\bdecline\b|incoming|swipe up|(?:전화|통화)(?:를)? 받|거절|수신 (?:전화|통화)|밀어서|밀면", re.I)


def adb(*args: str) -> bytes:
    try:
        done = subprocess.run([ADB, *args], stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise Refused(f"폰에 닿지 않는다: {type(exc).__name__}") from None
    if done.returncode:
        raise Refused(f"폰에 닿지 않는다: {line(done.stderr.decode('utf-8', 'replace'), 200)}")
    return done.stdout


def _shell(serial: str, command: str) -> str:
    """``command`` is read by the shell of the phone: nothing goes into it that has not been matched or quoted."""
    return adb("-s", serial, "shell", command).decode("utf-8", "replace")


def _address(device: str) -> ipaddress.IPv4Address | None:
    """The address of ``ip:port`` in his house or his tailnet; None for anything else, a name above all: what is typed into a phone,
    and the name that is asked for, would leave the house."""
    host, _, port = device.partition(":")
    host = "127.0.0.1" if host == "localhost" else host  # this machine's own name for itself
    try:
        at = ipaddress.IPv4Address(host)
    except ValueError:
        return None
    return at if re.fullmatch(r"[0-9]{1,5}", port) and 0 < int(port) < 65536 and any(at in net for net in _NEAR) else None


def named(device) -> str:
    device = str(device or "")
    if not _SERIAL_RE.fullmatch(device) or ":" in device and _address(device) is None:
        raise Refused("device는 phone {}가 보여 준 이름이나, 사설망·루프백·테일넷의 ip:port다. 컴퓨터 이름에 port를 붙인 것은 localhost 말고는 쓸 수 없다")
    return device


def connected() -> dict[str, str]:
    """serial -> model of every phone that can be reached now."""
    rows = (row.split() for row in adb("devices", "-l").decode("utf-8", "replace").splitlines()[1:])
    return {row[0]: line(next((word[6:] for word in row[2:] if word.startswith("model:")), "")) for row in rows if len(row) > 1 and row[1] == "device"}


def reach(serial: str) -> None:
    if serial in connected():
        return
    if ":" in serial:  # wireless debugging
        adb("connect", serial)
    if serial not in connected():
        raise Refused("그 폰은 연결돼 있지 않다. 폰의 무선 디버깅이 켜져 있는지 보스에게 말한다")


def standing(serial: str) -> bool:
    """Whether he has let every job at this phone beforehand. The model is the phone's own word: it counts only where no stranger can
    stand, on a cable or in his tailnet. What adb has found by itself on the network has no address for a name (``adb-..._adb-tls-connect._tcp``)."""
    at, cable = _address(serial), not any(sign in serial for sign in ":.")
    return (cable or at is not None and at in _TAILNET) and connected().get(serial) in STANDING


def step(given: dict) -> dict:
    """One step, checked, with nothing in it that the step does not need."""
    do = given.get("do") or "look"
    if do in ("look", "apps"):
        return {"do": do}
    if do == "open" and _PACKAGE_RE.fullmatch(str(given.get("package") or "")):
        return {"do": do, "package": given["package"]}
    if do == "tap" and all(isinstance(given.get(key), (int, float)) and 0 <= given[key] < 20000 for key in ("x", "y")):
        return {"do": do, "x": int(given["x"]), "y": int(given["y"])}
    if do == "scroll" and given.get("direction") in ("up", "down"):
        return {"do": do, "direction": given["direction"]}
    if do == "key" and given.get("key") in KEYS:
        return {"do": do, "key": given["key"]}
    if do == "text" and re.fullmatch(r"[ -~]{1,200}", str(given.get("text") or "")):  # ``input text`` types no Korean
        return {"do": do, "text": given["text"]}
    raise Refused("do는 look, apps, open(package), tap(x, y), scroll(direction: up, down), key(back, home, recents, wake), text(영문과 기호 200자까지) 가운데 하나다")


# ------------------------------------------------------------- the screen


def screen(serial: str) -> ET.Element:
    out = adb("-s", serial, "exec-out", "uiautomator dump /dev/tty")
    start, end = out.find(b"<?xml"), out.rfind(b"</hierarchy>")
    if start < 0 or end < 0:
        raise Refused("화면의 글을 읽지 못했다")
    try:
        return ET.fromstring(out[start : end + len(b"</hierarchy>")])
    except ET.ParseError:
        raise Refused("화면의 글을 읽지 못했다") from None


def _box(node: ET.Element) -> tuple[int, int, int, int]:
    found = _BOUNDS_RE.fullmatch(node.get("bounds") or "")
    return tuple(map(int, found.groups())) if found else (0, 0, 0, 0)  # type: ignore[return-value]


def _words(node: ET.Element) -> list[str]:
    return list(dict.fromkeys(word for word in (node.get("text"), node.get("content-desc")) if word))


def _touched(node: ET.Element) -> bool:
    return "true" in (node.get("clickable"), node.get("long-clickable"))


def _field(node: ET.Element) -> bool:
    return (node.get("class") or "").endswith("EditText")


def _shown(words) -> list[str]:
    """Texts of the screen as they may go on: without a line that is a password or a key."""
    from rex_observer import _drop_secret_lines

    return list(dict.fromkeys(kept for word in words if (kept := _drop_secret_lines(word))))


def _lines(root: ET.Element) -> list[str]:
    """The short texts of the screen, as he is to see them with a question: a box says above its buttons what they are about."""
    return _shown(line(word, 60) for node in root.iter("node") if node.get("password") != "true" for word in _words(node))[:16]  # enough to see whom a message is for


def _typed(root: ET.Element) -> list[str]:
    return _shown(line(node.get("text"), 200) for node in root.iter("node") if _field(node) and node.get("text") and node.get("password") != "true")


def _risky(nodes: list[ET.Element]) -> bool:
    """Whether what is pressed, the first of ``nodes``, or something in it says that it is hard to take back."""
    button = (nodes[0].get("class") or "").endswith("Button")
    for node in nodes:
        if any((button or len(word) <= SHORT) and (_RISKY_RE.search(word) or _YES_RE.fullmatch(word.strip())) for word in _words(node)):
            return True
        name = re.sub(r"(?<=[a-z])(?=[A-Z])", " ", (node.get("resource-id") or "").rsplit("/", 1)[-1]).replace("_", " ")  # an icon may say it only here
        if _RISKY_RE.search(name):
            return True
    return False


def _near(at: tuple[int, int, int, int], to: tuple[int, int, int, int]) -> bool:
    """In one row or column, with no more than half of ``at`` between them."""
    across, down = max(to[0] - at[2], at[0] - to[2]), max(to[1] - at[3], at[1] - to[3])
    return down < 0 and across <= (at[2] - at[0]) // 2 or across < 0 and down <= (at[3] - at[1]) // 2


def _beside(nodes: list[ET.Element], pressed: ET.Element) -> list[ET.Element]:
    """The words right beside a picture that is pressed, which name it: not those of another thing that takes a touch."""
    inside = set(pressed.iter("node"))
    if any(node.get("text") or any(_WAY_RE.fullmatch(word.strip()) for word in _words(node)) for node in inside):
        return []
    others = {one for node in nodes if _touched(node) and node not in inside and pressed not in node.iter("node") for one in node.iter("node")}
    at = _box(pressed)
    return [node for node in nodes if node.get("text") and not _field(node) and node not in others and _near(at, _box(node))]


def judge(serial: str, one: dict) -> dict:
    """What a step would touch: {"ask": whether he is to be asked, "label", "app", and what stands there, for his question}."""
    do = one["do"]
    free = {"ask": False, "label": "", "app": "", "bounds": "", "typed": [], "shows": []}
    if do not in ("tap", "scroll", "text"):
        return free
    try:
        root = screen(serial)
    except Refused:
        if do == "scroll":
            raise  # a swipe needs the size of the screen
        return free | {"ask": True}
    nodes = list(root.iter("node"))
    app = line(nodes[0].get("package") if nodes else "")
    seen = free | {"app": app, "typed": _typed(root), "shows": _lines(root)}
    if do == "scroll":
        return seen | {"ask": any(len(word) <= SHORT and _RINGING_RE.search(word) for word in (app, *(word for node in nodes for word in _words(node))))}
    if do == "text":
        return seen | {"ask": any(node.get("password") == "true" and node.get("focused") == "true" for node in nodes)}
    x, y = one["x"], one["y"]
    under = [(order, node) for order, node in enumerate(nodes) if (box := _box(node))[0] <= x < box[2] and box[1] <= y < box[3]]
    if not under:
        return seen | {"ask": True}

    # The smallest that takes a touch, and of equals the one drawn last, is what is pressed; else the smallest that stands there.
    def area(at: tuple[int, ET.Element]) -> tuple[int, int]:
        left, top, right, bottom = _box(at[1])
        return (right - left) * (bottom - top), -at[0]

    pressed = min([at for at in under if _touched(at[1])] or under, key=area)[1]
    inside = list(pressed.iter("node"))
    words = [word for node in inside for word in _words(node)]
    named = [node for node in _beside(nodes, pressed) if _risky([node])]
    ask = not _field(pressed) and (not words or bool(named) or _risky(inside))  # a touch of a field only puts the cursor there, whatever it is called
    words += [word for node in named for word in _words(node)]
    return seen | {"ask": ask, "label": " · ".join(_shown(line(word, 40) for word in words)[:3]), "bounds": pressed.get("bounds") or ""}


def perform(serial: str, one: dict) -> None:
    do = one["do"]
    if do == "open":
        rows = _shell(serial, f"cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER {one['package']}").split()
        if not rows or not re.fullmatch(r"[\w.]+/[\w.$]+", rows[-1]):
            raise Refused("그 이름의 앱이 없다. do: apps로 이름을 본다")
        _shell(serial, f"am start -n {shlex.quote(rows[-1])}")
    elif do == "tap":
        _shell(serial, f"input tap {one['x']} {one['y']}")
    elif do == "scroll":
        nodes = list(screen(serial).iter("node"))
        left, top, right, bottom = _box(nodes[0]) if nodes else (0, 0, 0, 0)
        x, low, high = (left + right) // 2, top + (bottom - top) * 7 // 10, top + (bottom - top) * 3 // 10
        _shell(serial, f"input swipe {x} {low} {x} {high} 300" if one["direction"] == "down" else f"input swipe {x} {high} {x} {low} 300")
    elif do == "key":
        _shell(serial, f"input keyevent {KEYS[one['key']]}")
    elif do == "text":
        _shell(serial, f"input text {shlex.quote(one['text'].replace(' ', '%s'))}")


def settle() -> None:
    time.sleep(SETTLE_S)


def devices() -> str:
    return "\n".join(f"{serial}  {model}" for serial, model in connected().items()) or "연결된 폰이 없다. 무선 디버깅 주소(ip:port)를 알면 device에 넣는다"


def apps(serial: str) -> str:
    return "\n".join(sorted(row.removeprefix("package:").strip() for row in _shell(serial, "pm list packages").splitlines() if row.startswith("package:")))


def view(serial: str, pictures: Path, picture: bool = False) -> str:
    """The screen in words, each with the point to tap it. With ``picture``, or when it has no words, a picture of it is laid into ``pictures``."""
    rows = []
    try:
        root = screen(serial)
    except Refused as exc:
        rows.append(str(exc))
        picture = True
    else:
        nodes = list(root.iter("node"))
        rows.append(f"앱 {line(nodes[0].get('package') if nodes else '')}, 화면 {nodes[0].get('bounds') if nodes else ''}")
        for node in nodes:
            words = [] if node.get("password") == "true" else _words(node)
            if not words and not _field(node) and not (_touched(node) and not any(_words(inner) for inner in node.iter("node"))):
                continue
            left, top, right, bottom = _box(node)
            marks = " (입력칸)" if _field(node) else " (누를 수 있음)" if _touched(node) else ""
            rows.append(f"[{(left + right) // 2},{(top + bottom) // 2}] {line(' · '.join(words), 200) or '(이름 없음)'}{marks}")
    text = "\n".join(_shown(rows))[:12_000]
    if picture:
        png = adb("-s", serial, "exec-out", "screencap -p")
        if (start := png.find(b"\x89PNG")) < 0:  # a folding phone may warn of its two screens before it
            return f"{text}\n화면의 사진은 찍지 못했다"
        pictures.mkdir(parents=True, exist_ok=True, mode=0o700)
        name = f"screen-{time.time_ns()}.png"
        (pictures / name).write_bytes(png[start:])
        text += f"\n화면의 사진: /in/phone/{name}"
    return text
