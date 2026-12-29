"""What a job of the agent may look at outside its box, and how. The box has no way out of its own: its broker (``agent_box.py``) calls these
functions, one for each tool, and every one of them only reads. What they fetch is laid into a folder the box sees but cannot write."""

from __future__ import annotations

import contextlib
import fnmatch
import html
import http.client
import ipaddress
import itertools
import json
import os
import re
import secrets
import shlex
import shutil
import socket
import ssl
import stat
import subprocess
import tempfile
import threading
import time
import unicodedata
import urllib.parse
from concurrent.futures import ThreadPoolExecutor
from datetime import date
from pathlib import Path

from agent_secrets import has_secret, secret_name

HOME = Path.home()
MAC = os.environ.get("VELODY_MAC", "mac-ego")
WALK_S, SIZES_S = 30.0, 150.0  # to go through a folder that is brought, and to measure all folders of one


class Refused(Exception):
    """Not to be read, or not there; the text is for the model."""


def run(argv: list[str], timeout: float = 20, **about) -> str:
    done = subprocess.run(argv, capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL, **about)
    if done.returncode and not done.stdout.strip():
        raise Refused(f"그건 지금 볼 수 없다: {done.stderr.strip()[-200:]}")
    return done.stdout


# What shows nothing, or shows elsewhere than it stands, though Python calls some of it printable.
UNSEEN_RE = re.compile("[\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u2028-\u202e\u2060-\u206f\u2800\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\U0001bca0-\U0001bca3\U0001d173-\U0001d17a\U000e0000-\U000e0fff]")


def line(text, limit: int = 60) -> str:
    """A name somebody else has given, as it may stand in a sentence: one line, with nothing in it that hides, turns the writing or ends a quotation."""
    text = " ".join("".join(" " if UNSEEN_RE.match(c) or not c.isprintable() else "’" if c == "'" else c for c in str(text or "")).split())
    return text if len(text) <= limit else text[:limit - 1] + "…"


TAB_LIST = "렉스 탭 목록"  # the bare names of his tabs, which every order to a tab looks at


def seen(name: str, given: dict, text: str) -> str:
    """What a look has shown a job of his, in words for him. Files that were copied are listed from where they lie (``Broker.has_read``)."""
    if name in ("find_files", "git_log") or name == "computer" and given.get("what") == "folder_sizes":
        about = {"find_files": "파일 이름", "git_log": "작업 기록", "computer": "폴더 이름"}[name]
        return line(f"{about}: {told(in_home(str(given.get('under' if name == 'find_files' else 'folder') or '~')))}", 200)
    if name in ("rex_tab", "rex_screen") and text.startswith("# "):
        return line(f"렉스 탭: {text.splitlines()[0][2:]}", 200)
    if name in ("rex_tabs", "rex_tab", "rex_screen"):
        return TAB_LIST if name == "rex_tabs" else "렉스 탭들이 하는 일"
    if name == "command":
        return line(f"명령의 결과: {given.get('command')}", 200)
    if name == "mac_look":
        return {"apps": "맥의 앱 목록", "status": "맥의 상태"}.get(given.get("what")) or line(f"맥의 파일 이름: {given.get('folder') or '~'}", 200)
    return line(f"맥의 {given.get('path')}", 200) if name == "mac_bring" else ""


# ------------------------------------------------------------------ files

# Hidden files hold what programs keep for themselves: keys, tokens, cookies, settings. None of it is ever looked into; nor is what is called like a secret.
SHUT = {"snap", "node_modules", "Library", "lost+found"}  # browsers of snap keep their profiles there
BRING_BYTES, BRING_FILES = 4 << 30, 5000


def as_his(path: str) -> str:
    """A path as the box may write it: a shell in there takes ~ for a home of its own."""
    return re.sub(r"^(?:~|/home/agent)(?=/|$)", str(HOME), path)


def in_home(path: str) -> Path:
    """The true place of a path of his; ``Refused`` when it lies outside his home or in something hidden."""
    if not isinstance(path, str) or not path or "\0" in path:
        raise Refused("경로가 없다")
    full = Path(os.path.realpath(os.path.join(HOME, as_his(path))))
    if full != HOME and HOME not in full.parents:
        raise Refused(f"보스의 홈 폴더 밖이라 볼 수 없다: {path[:120]}")
    parts = full.relative_to(HOME).parts
    if any(part.startswith(".") for part in parts) or parts and parts[0] in SHUT or any(secret_name(part) for part in parts):
        raise Refused(f"숨은 파일이거나 비밀이라 볼 수 없다: {path[:120]}")
    return full


def told(path: Path) -> str:
    return "~" if path == HOME else f"~/{path.relative_to(HOME)}"


def _walk(top: Path, until: float):
    """Files and folders below ``top`` that may be looked at; links are not followed."""
    left = [top]
    while left and time.monotonic() < until:
        with contextlib.suppress(OSError), os.scandir(left.pop()) as entries:
            for entry in entries:
                if entry.name.startswith(".") or entry.name in SHUT or secret_name(entry.name) or entry.is_symlink():
                    continue
                if entry.is_dir(follow_symlinks=False):
                    left.append(Path(entry.path))
                yield entry


def _named(top: Path, pattern: str, until: float, least: float = 0, newer: float = 0):
    """What is called like ``pattern`` below ``top``; ``fd`` goes through a million files in a second or two."""
    if (fd := shutil.which("fd") or shutil.which("fdfind") or shutil.which("fd", path=str(HOME / ".cargo/bin"))) is None:
        yield from (Path(entry.path) for entry in _walk(top, until) if fnmatch.fnmatch(entry.name.lower(), pattern))
        return
    out = subprocess.run([fd, "--no-ignore", "--ignore-case", "--absolute-path", "--print0", *(f"--exclude={name}" for name in SHUT),
                          *([f"--size=+{int(least)}b"] if least else []), *([f"--changed-within={int(newer * 24) or 1}h"] if newer else []), "--glob", "--", pattern, str(top)], capture_output=True, timeout=90, stdin=subprocess.DEVNULL).stdout
    for name in map(os.fsdecode, filter(None, out.split(b"\0"))):
        path = Path(name.rstrip("/"))
        if not any(secret_name(part) for part in path.relative_to(HOME).parts) and not path.is_symlink():
            yield path


def find_files(given: dict) -> str:
    top, name = in_home(str(given.get("under") or "~")), str(given.get("name") or "*")
    pattern = (name if re.search(r"[*?\[]", name) else f"*{name}*").lower()
    least, newer, sort = float(given.get("min_mb") or 0) * 1e6, float(given.get("newer_days") or 0), given.get("sort")
    until, found = time.monotonic() + 25, []
    for path in _named(top, pattern, until, least, newer):
        with contextlib.suppress(OSError):
            about = os.lstat(path)
            folder = stat.S_ISDIR(about.st_mode)
            if (least and (folder or about.st_size < least)) or newer and about.st_mtime < time.time() - newer * 86400:
                continue
            found.append((about.st_size if not folder else 0, about.st_mtime, folder, path))
    found.sort(key=lambda f: -f[0] if sort == "size" else -f[1] if sort == "newest" else str(f[3]))
    limit = min(int(given.get("limit") or 60), 300)
    lines = [f"{told(path)}{'/' if folder else ''}  {size / 1e6:.1f}MB  {time.strftime('%Y-%m-%d %H:%M', time.localtime(at))}" for size, at, folder, path in found[:limit]]
    more = f"\n({len(found)}개 가운데 {limit}개)" if len(found) > limit else ""
    return ("\n".join(lines) or "없다") + more + ("\n(시간이 다 돼서 일부만 봤다)" if time.monotonic() > until else "")


def bring(given: dict, into: Path) -> str:
    """Copies of his files, for the box to work on. The originals are never within its reach."""
    paths = given.get("paths")
    if not isinstance(paths, list) or not paths:
        raise Refused("paths에 가져올 파일이나 폴더를 적는다")
    brought, skipped, size = [], [], 0
    for top in [in_home(str(asked)) for asked in paths[:200]]:  # all of them are looked at before the first is copied
        until = time.monotonic() + WALK_S
        files = [Path(e.path) for e in _walk(top, until) if e.is_file(follow_symlinks=False)] if top.is_dir() else [top]
        if top.is_dir() and time.monotonic() > until:
            skipped.append(f"{told(top)}의 나머지 (너무 커서 시간 안에 다 보지 못했다. 일부만 가져왔으니, 폴더 안의 폴더를 하나씩 다시 가져온다)")
        for path in files:
            try:
                with open(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as source:
                    about = os.fstat(source.fileno())
                    if not stat.S_ISREG(about.st_mode):
                        continue
                    if has_secret(source, path.name):
                        skipped.append(f"{told(path)} (비밀이 들어 있거나, 들어 있는지 볼 수 없다. 보스가 허락해도 가져올 수 없다)")
                        continue
                    size += about.st_size
                    if size > BRING_BYTES or len(brought) >= BRING_FILES:
                        raise Refused("한 번에 가져오기에는 너무 많다. 필요한 것만 고른다")
                    source.seek(0)
                    copy = into / "files" / path.relative_to(HOME)
                    copy.parent.mkdir(parents=True, exist_ok=True)
                    with open(copy, "wb") as target:
                        shutil.copyfileobj(source, target, 1 << 20)
                    os.utime(copy, ns=(about.st_atime_ns, about.st_mtime_ns))
                    brought.append(f"{told(path)} -> /in/files/{path.relative_to(HOME)}")
            except OSError as exc:
                skipped.append(f"{told(path)} ({exc.strerror})")
    return "\n".join(brought[:100]) + (f"\n(모두 {len(brought)}개)" if len(brought) > 100 else "") + (f"\n가져오지 않은 것 {len(skipped)}개:\n" + "\n".join(skipped[:40]) if skipped else "") or "없다"


# --------------------------------------------------------- the computer

def _sizes(top: Path) -> str:
    """How much lies in every folder right below ``top``. One that takes too long is named: it may be the largest of all."""
    until, disk, own, folders = time.monotonic() + SIZES_S, top.stat().st_dev, 0, []
    with os.scandir(top) as entries:
        for entry in entries:
            with contextlib.suppress(OSError):
                about = entry.stat(follow_symlinks=False)
                if not stat.S_ISDIR(about.st_mode):
                    own += about.st_blocks * 512
                elif about.st_dev == disk:
                    folders.append(entry.path)

    def size(folder: str) -> int | None:
        try:
            return int(subprocess.run(["du", "-xsm", "--", folder], capture_output=True, timeout=max(0.1, until - time.monotonic()), stdin=subprocess.DEVNULL).stdout.split(b"\t")[0])
        except (subprocess.TimeoutExpired, ValueError):
            return None

    with ThreadPoolExecutor(8) as pool:
        sizes = list(zip(folders, pool.map(size, folders)))
    known = sorted(((mb, told(Path(folder))) for folder, mb in sizes if mb is not None), reverse=True)
    missed = [told(Path(folder)) for folder, mb in sizes if mb is None]
    lines = [f"{mb}MB  {folder}" for mb, folder in known[:40]] + [f"{own >> 20}MB  {told(top)}에 바로 있는 파일들"]
    if len(known) > 40:
        lines.append(f"(폴더 {len(known)}개 가운데 큰 것 40개)")
    if missed:
        lines.append(f"(재지 못한 폴더 {len(missed)}개: {', '.join(missed[:20])}. 여기에 더 큰 것이 있을 수 있다. 제일 큰 폴더가 무엇이라고 말하지 않는다)")
    return "\n".join(lines)


def computer(given: dict) -> str:
    what = given.get("what")
    fixed = {"disk": ["df", "-h", "-x", "tmpfs", "-x", "devtmpfs", "-x", "overlay", "-x", "squashfs", "-x", "efivarfs"], "memory": ["free", "-h"], "uptime": ["uptime"],
             "processes": ["ps", "-eo", "pid,comm,pcpu,pmem,etime", "--sort=-pmem"], "services": ["systemctl", "--user", "list-units", "--type=service", "--no-pager", "--plain", "--no-legend"],
             "ports": ["ss", "-ltnH"], "gpu": ["nvidia-smi", "--query-gpu=index,name,memory.used,memory.total,utilization.gpu,temperature.gpu", "--format=csv"]}
    if what in fixed:
        lines = run(fixed[what]).splitlines()
        return "\n".join(lines[:60]) + (f"\n({len(lines)}줄 가운데 앞의 60줄)" if len(lines) > 60 else "")
    if what == "folder_sizes":  # names and sizes, no content: what is hidden counts, too
        return _sizes(in_home(str(given.get("folder") or "~")))
    raise Refused("what은 disk, memory, uptime, processes, services, ports, gpu, folder_sizes 가운데 하나다")


def _open(path: Path) -> bool:
    """Whether a look may go into it: not hidden, no secret, no link on the way."""
    with contextlib.suppress(Refused):
        return in_home(str(path)) == path
    return False


# git as it is started in a folder of his. The settings of a repository can name programs, and one may have come as an archive with its own: nothing
# is fetched, by no way at all, for a fetch runs what they say; and nothing else of them that would run a program is left to them.
_GIT = ["git", "--no-lazy-fetch", "--no-pager", "-c", "core.fsmonitor=", "-c", "core.hooksPath=/dev/null", "-c", "core.pager=cat", "-c", "log.showSignature=false"]
_NO_FETCH = {"GIT_ALLOW_PROTOCOL": "none", "GIT_NO_LAZY_FETCH": "1"}


def _git(repo: Path, *args: str) -> str:
    return run([*_GIT, "-C", str(repo), *args], 15, env=os.environ | _NO_FETCH)


def _holder(place: Path) -> Path:
    """The folder that a repository's own one stands in: ``.git`` and what is inside are hidden, as they should be."""
    parts = place.parts
    return Path(*parts[:parts.index(".git")]) if ".git" in parts else place


def _stores(kept: Path, walked: set[str], deep: int = 0):
    """Where git looks for what a repository keeps: the folder of its objects, what is linked in it and in its packs, and the folders that
    ``info/alternates`` names, which may name more in turn. Each is given before anything is read of it."""
    yield kept
    if (real := os.path.realpath(kept)) in walked:  # git takes a folder once, however often it is named
        return
    walked.add(real)
    with contextlib.suppress(FileNotFoundError):
        yield from (kept / "pack").iterdir()
    with contextlib.suppress(FileNotFoundError):
        for part in kept.iterdir():
            yield part  # looked at before anything is read of it
            if len(part.name) == 2 and part.is_dir():  # a single object may be a link, too
                with os.scandir(part) as loose:
                    yield from (Path(one.path) for one in loose if one.is_symlink())
    rows = b""
    with contextlib.suppress(FileNotFoundError):
        rows = (kept / "info/alternates").read_bytes()
    for row in map(os.fsdecode, rows.split(b"\n")):  # as git reads it: a row ends at a newline and nowhere else, byte for byte
        if row and not row.startswith("#"):
            if row.startswith('"') or "\0" in row or deep > 5:  # not the path it looks like, or further than git goes
                raise Refused("alternates")
            yield from _stores(kept / row, walked, deep + 1)  # ".." goes up from where a link before it leads, as git takes it


def _readable(repo: Path) -> bool:
    """Whether all that git reads to show the commits of ``repo``, itself a folder a look may go into, is one too: what its ``.git`` is or names,
    and where its commits are kept, by a link or by a line that names another place."""
    own = [repo / one for one in _git(repo, "rev-parse", "--absolute-git-dir", "--git-common-dir").splitlines()]
    return all(_open(_holder(Path(os.path.realpath(place)))) for place in itertools.chain(own, _stores(own[-1] / "objects", set())))


def git_log(given: dict) -> str:
    """What was done in his projects, by the messages of the commits. Nothing a repository has configured is run (``_GIT``)."""
    top, days = in_home(str(given.get("folder") or "~")), min(max(int(given.get("days") or 7), 1), 400)
    repos = [top] if (top / ".git").exists() else [p for p in sorted(top.glob("*")) + sorted(top.glob("*/*")) if (p / ".git").is_dir() and not p.is_symlink() and _open(p)]
    out, missed = [], [told(repo) for repo in repos[60:]]
    for repo in repos[:60]:
        text = None
        with contextlib.suppress(subprocess.TimeoutExpired, Refused, OSError):
            if _readable(repo):
                text = _git(repo, "log", "--all", "--no-merges", f"--since={days}.days", "--no-ext-diff", "--no-textconv", "--date=short", "--format=%ad %an: %s", "-n", "150")
        if text is None:
            missed.append(told(repo))
        elif text.strip():
            out.append(f"## {told(repo)}" + (" (새것부터 150개만)" if text.count("\n") >= 150 else "") + f"\n{text}")
    text = "\n".join(out)
    return ((text[:40_000] or "본 곳에는 그 사이 커밋이 없다") + ("\n(너무 길어서 여기까지만)" if len(text) > 40_000 else "")
            + (f"\n(보지 못한 저장소 {len(missed)}개: {', '.join(missed[:20])})" if missed else ""))


# ------------------------------------------------------------------- web

AGENT = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0 Safari/537.36"
PAGE_BYTES, FILE_BYTES = 8 << 20, 200 << 20
LINKS, PAGES, SEARCHES = 120, 40, 40  # which link of a page is opened says something, too: so few links, so few pages in one job
_URL_RE = re.compile(r"https?://[^\s\"'<>()\[\]{}|\\^`]+")


def _public(host: str) -> str:
    """The address of a host out on the internet; never one of this machine, the house or the tailnet."""
    try:
        found = {info[4][0] for info in socket.getaddrinfo(host, None, socket.AF_INET, socket.SOCK_STREAM)}
    except (OSError, UnicodeError):
        raise Refused(f"그런 곳이 없다: {host[:80]}") from None
    if not found or not all(ipaddress.ip_address(ip).is_global and not ipaddress.ip_address(ip).is_multicast for ip in found):
        raise Refused("인터넷에 있는 곳만 볼 수 있다")
    return min(found)


def _get(url: str, headers: dict | None = None, body: bytes | None = None, limit: int = PAGE_BYTES, into: Path | None = None) -> tuple[str, str, bytes | Path]:
    """GET without any credentials (``body``: only for the search below); (final address, type, content). The address that was checked is the one connected to."""
    for _ in range(6):
        parts = urllib.parse.urlsplit(url)
        port = parts.port or {"http": 80, "https": 443}.get(parts.scheme)
        if parts.scheme not in ("http", "https") or port not in (80, 443) or not parts.hostname or parts.username is not None or parts.password is not None:
            raise Refused("http나 https 주소만 볼 수 있다")
        host = parts.hostname.encode("idna").decode() if not parts.hostname.isascii() else parts.hostname
        link = socket.create_connection((_public(host), port), 8)
        try:
            link.settimeout(20)
            if parts.scheme == "https":
                link = ssl.create_default_context().wrap_socket(link, server_hostname=host)
            call = http.client.HTTPConnection(host, port, timeout=20)
            call.sock = link
            path = urllib.parse.quote(urllib.parse.urlunsplit(("", "", parts.path or "/", parts.query, "")), safe="/%:@!$&'()*+,;=~?-._")
            call.request("POST" if body is not None else "GET", path, body, {"User-Agent": AGENT, "Accept-Language": "ko,en;q=0.8", "Accept-Encoding": "identity", **(headers or {})})
            reply = call.getresponse()
            if reply.status in (301, 302, 303, 307, 308) and reply.getheader("Location"):
                url = urllib.parse.urljoin(url, reply.getheader("Location"))
                continue
            if reply.status >= 400:
                raise Refused(f"그 페이지가 {reply.status}로 답했다")
            kind = (reply.getheader("Content-Type") or "").split(";")[0].strip().lower()
            if into is None or kind.startswith("text/") or kind in ("application/json", "application/xml", "application/xhtml+xml"):
                return url, kind, reply.read(limit)
            size = 0
            with open(into, "wb") as target:
                while piece := reply.read(1 << 16):
                    size += len(piece)
                    if size > FILE_BYTES:
                        raise Refused("파일이 너무 크다")
                    target.write(piece)
            return url, kind, into
        finally:
            link.close()
    raise Refused("다른 곳으로 너무 여러 번 넘긴다")


def _plain(page: str) -> str:
    page = re.sub(r"(?is)<(script|style|svg|noscript|template)\b.*?</\1>", " ", page)
    text = html.unescape(re.sub(r"<[^>]+>", "\n", re.sub(r"</?(?:mark|b|em|strong|span|i|a|td|th)\b[^>]*>", " ", page)))
    return "\n".join(line for line in (re.sub(r"\s+", " ", line).strip() for line in text.split("\n")) if line)


def _number_in(query: str, said: str) -> str:
    """A run of four or more digits that he has not said, however it is divided or spelled; the years about now are none."""
    spelled = str.maketrans("영공일이삼사오육륙칠팔구", "001234566789")

    def runs(text: str) -> list[str]:
        text = unicodedata.normalize("NFKC", text)
        return re.findall(r"\d{4,}", re.sub(r"(?<=\d)[^\w가-힣]+(?=\d)", "", re.sub(r"[영공일이삼사오육륙칠팔구](?:[\s.,-]*[영공일이삼사오육륙칠팔구]){3,}", lambda run: run[0].translate(spelled), text)))

    known, year = "|".join(runs(said)), date.today().year
    return next((run for run in runs(query) if run not in known and run not in map(str, range(year - 1, year + 2))), "")


class Web:
    """The web for one job. It opens only addresses that a search, a page before or his own words have named, and as they were named: an
    address made up in the box, or one with something hung on it, could carry what the box has read to whoever owns it."""

    def __init__(self, order: str):
        self.named: dict[str, str] = {}  # what may be opened
        self.said, self.number = order, 0
        self.pages, self.searches, self.shy = PAGES, SEARCHES, False
        self.lock = threading.Lock()
        self._name(_URL_RE.findall(order))

    def little(self) -> None:
        """The job has read something of his: from here on it looks up little, and no numbers of his. Which of many links it opens tells something, too:
        it opens only what a search from now on has found, or he has said, and none of the links it knew before or finds on a page."""
        self.pages, self.searches, self.shy, self.named = min(self.pages, 10), min(self.searches, 10), True, {}  # a page that is still on its way names its links in the old one
        self._name(_URL_RE.findall(self.said))

    def check(self, name: str, given: dict) -> None:
        """``Refused`` when this would be refused also after he has allowed it: then he is not asked."""
        if name == "open_page":
            self._known(given)
        if (self.pages if name == "open_page" else self.searches) <= 0:
            raise Refused("한 일에서 찾거나 열 수 있는 만큼 다 했다. 찾은 것으로 끝낸다")

    def _known(self, given: dict) -> str:
        if (url := self.named.get(self._key(str(given.get("url") or "")))) is None:
            raise Refused("찾은 결과나 읽은 페이지나 보스의 말에 나온 주소만 열 수 있다. 보스의 파일이나 탭을 읽은 뒤에는 그 뒤에 찾은 결과와 보스가 말한 주소만 된다. search_web으로 먼저 찾는다")
        return url

    @staticmethod
    def _key(url: str) -> str:
        return urllib.parse.urldefrag(url.strip()).url.rstrip("/.,")

    def _name(self, urls, named: dict[str, str] | None = None) -> None:
        for url in urls:
            (self.named if named is None else named).setdefault(self._key(url), url)

    def search(self, given: dict) -> str:
        query = " ".join(str(given.get("query") or "").split())[:200]
        if not query:
            raise Refused("query가 없다")
        if self.shy and (number := _number_in(query, self.said)):
            raise Refused(f"보스가 말하지 않은 긴 숫자는 찾을 수 없다: {number}")
        with self.lock:
            self.searches -= 1
            named = self.named
            if self.searches < 0:
                raise Refused("한 일에서 찾을 수 있는 만큼 찾았다. 찾은 것으로 끝낸다")
        try:
            raw = _get("https://search.parallel.ai/mcp", {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}, json.dumps(
                {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "web_search", "arguments": {"objective": f"{query} (today is {date.today()})", "search_queries": [query]}}}).encode())[2].decode("utf-8", "replace")
            answer = json.loads(raw if raw.lstrip().startswith("{") else re.search(r"(?m)^data:\s*(\{.*)$", raw)[1])
            pages = json.loads(answer["result"]["content"][0]["text"])["results"][:8]
            self._name((page["url"] for page in pages), named)
            if pages:
                return "\n\n".join(f"{page.get('title') or ''}\n{page['url']} {page.get('publish_date') or ''}\n" + "\n".join(page.get("excerpts") or [])[:1500] for page in pages)
        except (Refused, OSError, ValueError, KeyError, IndexError, TypeError, http.client.HTTPException):
            pass  # its limit is spent, or it is away
        page = _get("https://m.search.naver.com/search.naver?" + urllib.parse.urlencode({"query": query}))[2].decode("utf-8", "replace")
        links = [url for url in dict.fromkeys(map(html.unescape, re.findall(r'href="(https?://[^"]+)"', page))) if not re.search(r"//[^/]*(?:naver\.|pstatic|navercorp)", url) or "blog.naver" in url][:25]
        self._name(links, named)
        return _plain(page)[:9000] + "\n\n주소:\n" + "\n".join(links)

    def open(self, given: dict, into: Path) -> str:
        url = self._known(given)
        with self.lock:
            named = self.named
            self.pages -= 1
            if self.pages < 0:
                raise Refused("한 일에서 열 수 있는 만큼 열었다. 읽은 것으로 끝낸다")
            self.number += 1
            number = self.number
        (into / "web").mkdir(parents=True, exist_ok=True)
        name = re.sub(r"[^\w.\-가-힣]", "_", urllib.parse.unquote(urllib.parse.urlsplit(url).path.rsplit("/", 1)[-1]))[-80:].lstrip(".") or "file"
        final, kind, content = _get(url, into=into / "web" / f"{number}-{name}")
        if isinstance(content, Path):
            return f"파일로 받았다: /in/web/{content.name} ({kind}, {content.stat().st_size} bytes)"
        text = content.decode("utf-8", "replace")
        if charset := re.search(rb"(?i)charset=[\"']?([\w-]+)", content[:3000]):
            with contextlib.suppress(LookupError):
                text = content.decode(charset[1].decode(), "replace")
        if "html" not in kind:
            text = text[:60_000]
            if not self.shy:
                self._name(_URL_RE.findall(text)[:LINKS], named)
            return text
        if self.shy:
            return _plain(text)[:40_000]
        links = {}
        for found in re.finditer(r"(?is)<a\b[^>]*\bhref=[\"']([^\"'#][^\"']*)[\"'][^>]*>(.*?)</a>", text):
            with contextlib.suppress(ValueError):
                links.setdefault(urllib.parse.urljoin(final, html.unescape(found[1])), _plain(found[2]).replace("\n", " ")[:80])
        links = dict([(url, label) for url, label in links.items() if url.startswith("http") and label][:LINKS])
        self._name(links, named)
        return _plain(text)[:40_000] + "\n\n이 페이지의 링크:\n" + "\n".join(f"{label}: {url}" for url, label in links.items())


# ------------------------------------------------------------------- Rex

def rex(*argv: str) -> str:
    return run([shutil.which("rex") or str(HOME / ".local/bin/rex"), *argv], 15)


def tabs() -> list[dict]:
    """Every terminal there is now: {"block", "session", "tab", "title", "program"}."""
    out = []
    for session in json.loads(rex("ls", "--json"))["sessions"]:
        with contextlib.suppress(Refused, ValueError, KeyError):
            view = json.loads(rex("api", "call", "-s", session["session_id"], "session.view", "{}"))
            for window in view.get("windows", []):
                for block in dict.fromkeys(re.findall(r'"block_id":\s*"([^"]+)"', json.dumps(window))):
                    asks = ["block", "call", "-s", session["session_id"], "-b", block]
                    about = {"block": block, "session_id": session["session_id"], "session": session.get("label", ""), "tab": window.get("label", ""), "title": "", "program": ""}
                    for key, method in (("title", "title"), ("program", "process")):
                        with contextlib.suppress(Refused, ValueError):
                            said = json.loads(rex(*asks, method, "{}"))
                            about[key] = _program(said) if key == "program" else str(said.get("title") or "") if isinstance(said, dict) else ""
                    out.append(about)
    return out


def _program(said) -> str:
    """The name of what runs in front in a tab, out of Rex's answer about its ``process``: of ``foreground``, else of ``child``, the script it runs, else
    what it calls itself, else its name. "" when the answer does not say."""
    runs = said.get("foreground") or said.get("child") if isinstance(said, dict) else None
    named = next((runs[key] for key in ("script", "argv0", "name") if isinstance(runs.get(key), str) and runs[key]), "") if isinstance(runs, dict) else ""
    return Path(named).name.lstrip("-")


def rex_tabs(given: dict) -> str:
    return "\n".join(f"{t['block']}  세션 {line(t['session'])} / 탭 {line(t['tab'])} / {line(t['title'], 80)} ({line(t['program'], 40)})" for t in tabs()) or "열린 탭이 없다"


def rex_tab(given: dict) -> str:
    import rex_observer

    about = str(given.get("about") or "").strip()
    observer = rex_observer.RexObserver()
    return "\n".join(observer.tab_brief(60)) if not about else observer.tab_document(about)


def rex_screen(given: dict) -> str:
    import rex_observer

    block = next((t for t in tabs() if t["block"] == given.get("block")), None)
    if block is None:
        raise Refused("그런 탭이 없다. rex_tabs로 먼저 찾는다")
    return f"# {line(block['session'])} / {line(block['tab'])}\n" + rex_observer._drop_secret_lines(rex("capture", "-s", block["session_id"], "-b", block["block"], "--trim")[-12_000:])


# --------------------------------------------------------------- the Mac

def mac(command: str, timeout: float = 20, **about) -> subprocess.CompletedProcess:
    return subprocess.run(["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", MAC, command], capture_output=True, timeout=timeout, **({"stdin": subprocess.DEVNULL} | about))


def mac_path(path: str) -> str:
    """A path of the Mac's home, quoted for its shell."""
    parts = re.sub(r"^(?:~|/Users/[^/]+)/?", "", str(path or "")).strip("/").split("/")
    folded = [unicodedata.normalize("NFKC", part).casefold() for part in parts]  # its disk does not tell ~/library from ~/Library
    if parts != [""] and any(not part or part.startswith(".") or part == "library" or secret_name(part) or not part.isprintable() for part in folded):
        raise Refused("맥의 그곳은 볼 수 없다")
    return "~/" + shlex.quote("/".join(parts)) if parts != [""] else "~"


def mac_look(given: dict) -> str:
    what = given.get("what")
    commands = {"apps": "osascript -e 'tell application \"System Events\" to get name of every process whose background only is false'", "status": "sw_vers -productVersion; uptime; df -h / | tail -1; pmset -g batt | tail -1"}
    command = commands.get(what) or (f"ls -lhT {mac_path(given.get('folder') or '')}" if what == "files" else None)
    if command is None:
        raise Refused("what은 apps, files, status 가운데 하나다")
    done = mac(command)
    if done.returncode == 255:
        raise Refused("맥에 닿지 않는다. 꺼져 있거나 밖에 있다")
    return done.stdout.decode("utf-8", "replace")[:12_000] or done.stderr.decode("utf-8", "replace")[-300:]


def mac_bring(given: dict, into: Path) -> str:
    path = mac_path(given.get("path") or "")
    name = str(given.get("path")).rstrip("/").rsplit("/", 1)[-1]
    (into / "mac").mkdir(parents=True, exist_ok=True)
    # No name until it has been looked through: a broker that is killed while it comes leaves nothing of it behind.
    with tempfile.TemporaryFile(dir=into.parent) as held:
        done = subprocess.run(["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", MAC, f"test -f {path} && head -c {FILE_BYTES} {path}"], stdout=held, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, timeout=600)
        held.seek(0)
        secret = has_secret(held, name)
        if done.returncode or secret:
            raise Refused("비밀이 들어 있거나 들어 있는지 볼 수 없어서 가져오지 않았다" if secret else "맥에 닿지 않거나 그런 파일이 없다")
        held.seek(0)
        copy = into.parent / f"mac-{secrets.token_hex(4)}"  # whole before the box sees it
        try:
            with open(copy, "wb") as target:
                shutil.copyfileobj(held, target, 1 << 20)
            copy.replace(into / "mac" / name)
        finally:
            copy.unlink(missing_ok=True)
    return f"/in/mac/{name} ({(into / 'mac' / name).stat().st_size} bytes)"
