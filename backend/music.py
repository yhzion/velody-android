"""Music search, playlist building, caching and synced lyrics."""

from __future__ import annotations

import collections
import contextlib
import dataclasses
import difflib
import functools
import json
import logging
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.request
import uuid
from concurrent.futures import FIRST_COMPLETED, Future, ThreadPoolExecutor, wait
from collections.abc import Callable, Iterator
from pathlib import Path
from urllib.parse import urlencode

DEFAULT_CACHE_DIR = Path.home() / ".local/share/velody/music"
COOKIE_FILE = Path(os.environ.get("VELODY_YOUTUBE_COOKIES", Path.home() / ".config" / "velody" / "youtube-cookies.txt"))  # his YouTube sign-in, when he has exported it (README)
MAC_COOKIES = COOKIE_FILE.with_name("youtube-cookies-mac.txt")  # that of the browser on his Mac, taken from there (``refresh_cookies_from_mac``)
EGO_BROWSER = os.environ.get("VELODY_EGO_BROWSER", "ego-browser")  # the command that runs a script in that browser (README)
CACHE_CAP_BYTES = 2 * 1024**3
USER_AGENT = "velody/1.0"
TIMEOUT_S = 120
log = logging.getLogger("velody.music")

_TRACK_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
_HANGUL_RE = re.compile(r"[가-힣]")
_LRC_LINE_RE = re.compile(r"^((?:\[\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?\])+)\s*(.*)$")
_LRC_TAG_RE = re.compile(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]")
_LRC_META_RE = re.compile(r"^\[[A-Za-z]{1,10}:[^\]]*\]$")
_TOPIC_RE = re.compile(r"\s*-\s*topic\s*$", re.IGNORECASE)
_SIGN_IN_RE = re.compile(r"Sign in to confirm you.re not a bot")  # YouTube's words to a computer it does not trust


class MusicError(RuntimeError):
    """Raised when yt-dlp or an audio conversion fails."""


class SignInRequired(MusicError):
    """YouTube would not give this computer the song as anybody: it asks him to sign in ("Sign in to confirm you're not a bot"). `signed`:
    it would not as him either, with any of the cookies there are."""

    def __init__(self, why: str, signed: bool = False):
        super().__init__(why)
        self.signed = signed


def _ytdlp_bin() -> str:
    # The user-site (pip) build is kept current; the distro package goes stale
    # and YouTube then answers 403. systemd units do not put ~/.local/bin on PATH.
    user_build = Path.home() / ".local/bin/yt-dlp"
    if user_build.exists():
        return str(user_build)
    return shutil.which("yt-dlp") or "yt-dlp"


def _run_ytdlp(args: list[str], runner) -> str:
    if runner is not None:
        try:
            result = runner(list(args))
        except MusicError as exc:
            raise _told_apart(exc) from exc
        except Exception as exc:
            raise _told_apart(MusicError(f"yt-dlp failed: {exc}")) from exc
    else:
        try:
            proc = subprocess.run(
                [_ytdlp_bin(), *args], stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=TIMEOUT_S,
            )
        except Exception as exc:
            raise MusicError(f"yt-dlp could not run: {exc}") from exc
        if proc.returncode != 0:
            said = (proc.stderr or proc.stdout or "").strip()
            shown = said
            if "--cookies" in args:  # yt-dlp quotes a line of a cookie file that it cannot read: only what it says of the video is repeated
                shown = "\n".join(line for line in said.splitlines() if line.startswith("ERROR: [")) or "its words are not kept, they may quote the cookie file"
            raise _told_apart(MusicError(f"yt-dlp failed ({proc.returncode}): {shown[:500]}"), said)
        result = proc.stdout
    if hasattr(result, "stdout"):
        result = result.stdout
    if isinstance(result, bytes):
        result = result.decode("utf-8", "replace")
    if not isinstance(result, str):
        raise MusicError("yt-dlp runner returned no output")
    return result


_refused_at = float("-inf")  # when YouTube last refused this one


def _told_apart(error: MusicError, said: str = "") -> MusicError:
    """The same error, as ``SignInRequired`` when it is YouTube's refusal of this computer (in it, or in all that yt-dlp has `said`);
    that is remembered (``refused``)."""
    global _refused_at
    if not _SIGN_IN_RE.search(said or str(error)):
        return error
    _refused_at = time.monotonic()
    return SignInRequired(str(error))


def refused() -> bool:
    """Whether YouTube has refused this computer in the last ``REFUSED_S``."""
    return time.monotonic() - _refused_at < REFUSED_S


FORMAT = "bestaudio[ext=m4a]/bestaudio"  # taken as it is: turning the other formats into this one costs 4 to 6 s
# Who solves YouTube's riddle in JavaScript is looked up in 3 s and asked to wait 4 to 5 s more. Who does not is answered as another kind
# of device: in 1 s, and asked for no wait. The boss has chosen to try that first (2026-12-24, #156). It may be offered less, so only
# this is taken; any wait that is asked for is kept on either way.
FORMAT_UNSOLVED = "bestaudio[ext=m4a][abr>100]"
HELPER_IDLE_S = 3600.0
SEARCH_S = 10.0  # a search takes about 1 s
REFUSED_S = 2 * 3600.0  # so long YouTube went on refusing this computer (2026-12-25: from 06:02 to 08:03)
REFRESH_S = 300.0  # so long his Mac is not asked for cookies again, whatever it has answered
REFRESH_TIMEOUT_S = 30.0  # it answers in 1 to 2 s; one that sleeps does not answer at all


class Helper:
    """yt-dlp as a process that stays for the next search, so that a request pays for its start once. It ends after ``HELPER_IDLE_S``
    without work, so nothing lives through an update of yt-dlp for long. Whatever goes wrong in it, the caller has the command line."""

    def __init__(self, command: tuple[str, ...] = (sys.executable, str(Path(__file__).resolve()), "helper")):
        self._command = command
        self._lock = threading.Lock()
        self._process: subprocess.Popen | None = None
        self._asked: dict[int, Future] = {}
        self._count = 0

    def _start(self) -> None:
        if self._process is None:
            self._process = subprocess.Popen(self._command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            self._asked = {}
            threading.Thread(target=self._read, args=(self._process, self._asked), daemon=True).start()

    def warm(self) -> None:
        """Starts it before it is needed. Asks nobody anything."""
        with self._lock, contextlib.suppress(OSError):
            self._start()

    def ask(self, do: str, what: str, more, timeout: float = TIMEOUT_S):
        with self._lock:
            try:
                self._start()
            except OSError as exc:
                raise MusicError(f"the yt-dlp helper does not start: {exc}") from exc
            process, asked = self._process, self._asked
            self._count += 1
            number, answer = self._count, Future()
            asked[number] = answer
            try:
                process.stdin.write(json.dumps([number, do, what, more]) + "\n")
                process.stdin.flush()
            except OSError as exc:
                asked.pop(number, None)
                raise MusicError(f"the yt-dlp helper is gone: {exc}") from exc
        try:
            good, result = answer.result(timeout)
        except TimeoutError as exc:
            self._let_go(process)  # one that hangs would keep the next ones waiting, too
            raise MusicError("the yt-dlp helper does not answer") from exc
        if not good:
            raise _told_apart(MusicError(result))
        return result

    def _let_go(self, process: subprocess.Popen) -> None:
        with self._lock:
            if self._process is process:
                self._process = None  # from here on nobody asks this one any more
        process.kill()

    def _read(self, process: subprocess.Popen, asked: dict[int, Future]) -> None:
        with contextlib.suppress(ValueError):
            for line in process.stdout:
                number, good, result = json.loads(line)
                asked.pop(number).set_result((good, result))
        self._let_go(process)
        process.wait()
        for pipe in (process.stdin, process.stdout):
            with contextlib.suppress(OSError):
                pipe.close()
        for answer in asked.values():
            answer.set_result((False, "the yt-dlp helper has ended"))


_helper = Helper()
warm = _helper.warm


def _help() -> None:
    """The helper's side: a line of JSON for every request, answered in any order."""
    import yt_dlp

    out, quiet = os.fdopen(os.dup(1), "w"), {"quiet": True, "no_warnings": True, "noprogress": True}
    os.dup2(2, 1)  # nothing else gets between the answers
    telling, busy, last = threading.Lock(), set(), time.monotonic()

    def searcher() -> yt_dlp.YoutubeDL:
        ytdlp = yt_dlp.YoutubeDL({**quiet, "extract_flat": "in_playlist"})
        ytdlp.get_info_extractor("YoutubeSearch")
        return ytdlp

    def fetcher(**how) -> yt_dlp.YoutubeDL:
        ytdlp = yt_dlp.YoutubeDL({**quiet, **how, "postprocessors": [{"key": "FFmpegExtractAudio", "preferredcodec": "m4a"}],
                                  "extractor_args": {"youtube": {"skip": ["hls", "dash"]}}})  # what is taken is neither
        ytdlp.get_info_extractor("Youtube")
        return ytdlp

    def unsolved() -> yt_dlp.YoutubeDL:
        return fetcher(format=FORMAT_UNSOLVED, js_runtimes={})

    def solved(**how) -> yt_dlp.YoutubeDL:
        return fetcher(format=FORMAT, **how)

    # Each is used by one request at a time, and keeps its connection and the site's player for the next.
    idle = {searcher: [searcher(), searcher()], unsolved: [unsolved()], solved: [solved()]}

    @contextlib.contextmanager
    def one(kind: Callable[[], yt_dlp.YoutubeDL]) -> Iterator[yt_dlp.YoutubeDL]:
        try:
            ytdlp = idle[kind].pop()
        except IndexError:
            ytdlp = kind()
        yield ytdlp
        idle[kind].append(ytdlp)  # one that has failed is not used again

    def search(what: str, limit: int) -> list[dict]:
        with one(searcher) as ytdlp:
            found = ytdlp.extract_info(f"ytsearch{limit}:{what}", download=False)
        return [{key: entry.get(key) for key in ("id", "title", "uploader", "channel", "duration", "thumbnails")} for entry in found["entries"]]

    def fetch(track_id: str, pattern: str) -> str:
        """Returns why it had to be fetched the long way; empty when it had not."""
        try:
            take(unsolved, track_id, pattern)
        except yt_dlp.utils.YoutubeDLError as exc:
            for half in Path(pattern).parent.glob(f"{track_id}.*.part"):  # it may be another sound, and would be gone on with
                half.unlink(missing_ok=True)
            take(solved, track_id, pattern)
            return str(exc)[:200]
        return ""

    def take(kind: Callable[[], yt_dlp.YoutubeDL], track_id: str, pattern: str) -> None:
        with one(kind) as ytdlp:
            download(ytdlp, track_id, pattern)

    def signed(track_id: str, how: list[str]) -> None:
        """The long way, as the account whose cookies are in a file, `how` being the pattern and that file: for a computer that YouTube
        refuses as anybody. A new yt-dlp for every song, so that cookies that have been renewed are used from the next song on."""
        pattern, cookies = how
        download(solved(cookiefile=cookies), track_id, pattern)

    def download(ytdlp: yt_dlp.YoutubeDL, track_id: str, pattern: str) -> None:
        ytdlp.params["outtmpl"] = {**ytdlp.params["outtmpl"], "default": pattern}
        video = ytdlp.extract_info(f"https://www.youtube.com/watch?v={track_id}", download=False)
        # The site asks for this wait. yt-dlp keeps it in whole seconds and so up to one too long; it runs from the page, not from here.
        time.sleep(max(0.0, (video.get("available_at") or 0) - time.time()))
        ytdlp.process_info(video)

    def answer(number: int, do: str, what: str, more) -> None:
        nonlocal last
        try:
            good, result = True, {"search": search, "fetch": fetch, "sign in": signed}[do](what, more)
        except Exception as exc:  # noqa: BLE001 - it is told to who has asked
            good, result = False, f"yt-dlp failed: {str(exc)[:500]}"
        with telling:
            print(json.dumps([number, good, result]), file=out, flush=True)
            busy.discard(number)
            last = time.monotonic()

    def rest() -> None:
        while busy or time.monotonic() - last < HELPER_IDLE_S:
            time.sleep(5)
        os._exit(0)

    threading.Thread(target=rest, daemon=True).start()
    pool = ThreadPoolExecutor(12)
    for line in sys.stdin:
        request = json.loads(line)
        busy.add(request[0])
        pool.submit(answer, *request)
    os._exit(0)  # who has asked is gone


def _clean_artist(name: str) -> str:
    cleaned = _TOPIC_RE.sub("", (name or "").strip()).strip()
    return cleaned or "Unknown"


_OTHERWISE_RE = re.compile(r"\bcover(?:ed)?\b|커버|sung by|line distribution|karaoke|노래방|nightcore|sped[ -]up|\bslowed\b|\b8d\b", re.IGNORECASE)  # not as on the record


def _rank_entry(entry: dict) -> float:
    title = str(entry.get("title") or "").lower()
    score = 0.0
    if "official audio" in title:
        score += 5
    elif "audio" in title:
        score += 3
    if "가사" in title:
        score += 4
    if "lyrics" in title or "lyric" in title:
        score += 4
    if "music video" in title:
        score -= 4
    if "m/v" in title:
        score -= 4
    if re.search(r"\bmv\b", title):
        score -= 3
    if re.search(r"\blive\b", title):
        score -= 2
    if "reaction" in title:
        score -= 4
    if _OTHERWISE_RE.search(title):
        score -= 6
    if "official" in title and "official audio" not in title:
        score += 1
    duration = entry.get("duration")
    if isinstance(duration, (int, float)) and duration > 0:
        score += 2 if 90 <= duration <= 480 else -2
    uploader = str(entry.get("uploader") or entry.get("channel") or "")
    if uploader.lower().rstrip().endswith("- topic"):
        score += 1
    return score


def sung(track: dict) -> bool:
    """Whether this upload most likely has the song as it is on the record: one with its lyrics, or the official audio."""
    return not re.search(r"remix|리믹스", track["title"], re.IGNORECASE) and _rank_entry({"title": track["title"], "duration": track.get("duration_ms", 0) / 1000, "uploader": track.get("artist")}) >= 6


def _thumbnail(entry: dict, video_id: str) -> str:
    thumb = entry.get("thumbnail")
    if isinstance(thumb, str) and thumb.startswith("http"):
        return thumb
    thumbs = entry.get("thumbnails")
    if isinstance(thumbs, list):
        for item in reversed(thumbs):
            if isinstance(item, dict):
                url = item.get("url")
                if isinstance(url, str) and url.startswith("http"):
                    return url
    return f"https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"


def _to_track(entry: dict) -> dict | None:
    video_id = str(entry.get("id") or "").strip()
    title = str(entry.get("title") or "").strip()
    if not video_id or not title:
        return None
    raw_artist = entry.get("uploader") or entry.get("channel") or entry.get("artist") or ""
    duration = entry.get("duration")
    duration_ms = int(round(float(duration) * 1000)) if isinstance(duration, (int, float)) and duration > 0 else 0
    return {
        "id": video_id,
        "title": title,
        "artist": _clean_artist(str(raw_artist)),
        "duration_ms": duration_ms,
        "thumbnail": _thumbnail(entry, video_id),
        "video": {"title": title, "channel": _clean_artist(str(raw_artist))},  # a song may be called otherwise, its video never is
    }


def _parse_entries(raw: str) -> list[dict]:
    try:
        data = json.loads(raw)
    except (json.JSONDecodeError, TypeError) as exc:
        raise MusicError(f"yt-dlp returned invalid JSON: {exc}") from exc
    entries = data.get("entries") if isinstance(data, dict) else data
    if not isinstance(entries, list):
        return []
    return [entry for entry in entries if isinstance(entry, dict)]


MAX_SONG_SECONDS = 600
_COMPILATION_RE = re.compile(
    r"playlist|플레이리스트|플리|\bmix\b|mixtape|compilation|nonstop|non-stop|모음|연속\s*듣기|"
    r"\d+\s*(?:시간|hours?|hrs?)\b|\d+\s*곡|top\s*\d+|best\s*\d+",
    re.IGNORECASE,
)


def is_single_song(entry: dict) -> bool:
    """False for compilations, loops and long mixes: Velody offers songs, not hour-long videos."""
    duration = entry.get("duration")
    if isinstance(duration, (int, float)) and duration > MAX_SONG_SECONDS:
        return False
    return not _COMPILATION_RE.search(str(entry.get("title") or ""))


def search(query: str, limit: int = 5, runner=None) -> list[dict]:
    query = (query or "").strip()
    if not query or limit <= 0:
        return []
    entries = None
    if runner is None:
        try:
            entries = _helper.ask("search", query, limit, SEARCH_S)
        except MusicError as exc:
            log.warning("search without the helper: %s", exc)
    if entries is None:
        entries = _parse_entries(_run_ytdlp(["--flat-playlist", "--dump-single-json", f"ytsearch{limit}:{query}"], runner))
    ranked = []
    for index, entry in enumerate(entries):
        track = _to_track(entry)
        if track is None or not is_single_song(entry):
            continue
        ranked.append((-_rank_entry(entry), index, track))
    ranked.sort(key=lambda item: (item[0], item[1]))
    return [track for _, _, track in ranked[:limit]]


_KO_EN = {
    "신나는": "upbeat",
    "신남": "upbeat",
    "흥겨운": "upbeat",
    "경쾌한": "upbeat",
    "잔잔한": "calm",
    "조용한": "calm",
    "차분한": "calm",
    "겨울": "winter",
    "봄": "spring",
    "여름": "summer",
    "가을": "autumn",
    "노래": "songs",
    "곡": "songs",
    "음악": "music",
    "크리스마스": "christmas",
    "카페": "cafe",
    "비": "rainy",
    "비오는": "rainy",
    "드라이브": "drive",
    "밤": "night",
    "새벽": "late night",
    "공부": "study",
    "집중": "focus",
    "운동": "workout",
    "행복한": "happy",
    "슬픈": "sad",
    "로맨틱": "romantic",
    "재즈": "jazz",
    "발라드": "ballad",
    "힙합": "hip hop",
    "팝": "pop",
    "락": "rock",
    "인디": "indie",
    "클래식": "classical",
    "플레이리스트": "",
    "모음": "",
}

_TOKEN_ORDER = {
    "winter": 0,
    "spring": 0,
    "summer": 0,
    "autumn": 0,
    "christmas": 0,
    "rainy": 0,
    "night": 0,
    "late night": 0,
    "cafe": 0,
    "drive": 0,
    "study": 0,
    "focus": 0,
    "workout": 0,
    "upbeat": 1,
    "calm": 1,
    "happy": 1,
    "sad": 1,
    "romantic": 1,
    "songs": 2,
    "music": 2,
    "jazz": 2,
    "ballad": 2,
    "hip hop": 2,
    "pop": 2,
    "rock": 2,
    "indie": 2,
    "classical": 2,
}


def _english_mood(mood: str) -> str | None:
    text = mood.replace("비 오는", "비오는")
    mapped: list[tuple[int, int, str]] = []
    for index, word in enumerate(text.split()):
        word = word.strip(".,!?~")
        if not word:
            continue
        if _HANGUL_RE.search(word):
            english = _KO_EN.get(word)
            if english is None:
                stem = re.sub(r"(한|은|는|의|에|를|이|가|도|와|과|로)$", "", word)
                english = _KO_EN.get(stem)
            if not english:
                continue
            mapped.append((_TOKEN_ORDER.get(english, 1), index, english))
        else:
            mapped.append((_TOKEN_ORDER.get(word.lower(), 1), index, word))
    if not mapped:
        return None
    tokens = [token for _, _, token in sorted(mapped, key=lambda item: (item[0], item[1]))]
    if not any(token in ("songs", "music") or _TOKEN_ORDER.get(token) == 2 for token in tokens):
        tokens.append("songs")
    return " ".join(tokens)


def _build_queries(mood: str) -> list[str]:
    mood = (mood or "").strip()
    if not mood:
        return []
    if _HANGUL_RE.search(mood):
        first = f"{mood} 노래" if "노래" not in mood else mood
        english = _english_mood(mood)
        second = f"{english} official audio" if english else f"{mood} official audio"
        return [first, second]
    return [f"{mood} songs", f"{mood} official audio"]


def _normalize_title(title: str) -> str:
    normalized = (title or "").lower()
    normalized = re.sub(r"\([^)]*\)|\[[^\]]*\]", " ", normalized)
    normalized = re.sub(r"\b(?:feat|ft)\.?\s+.*$", " ", normalized)
    normalized = re.sub(r"[^0-9a-z가-힣]+", " ", normalized)
    return re.sub(r"\s+", " ", normalized).strip()


_NOISE_RE = re.compile(r"\b(?:official|audio|video|lyrics?|mv|m v|hd|4k|eng|rom|han|sub)\b|가사|해석|번역|자막|뮤비|발음|듣기", re.IGNORECASE)


def _tokens(text: str) -> list[str]:
    bare = "".join(c for c in unicodedata.normalize("NFKD", text or "") if unicodedata.category(c) != "Mn")
    bare = re.sub(r"['’‘`]", "", unicodedata.normalize("NFC", bare).lower())
    return re.findall(r"[^\W_]+", bare)


def _called(name: str) -> set[str]:
    """Every way a name is written: "아일릿 (ILLIT)" is all of it, 아일릿, and illit."""
    names = [name, *_apart(re.sub(r"[(\[]\s*with\b.*|[(\[]?\b(?:feat|ft|prod)\b\.?.*", "", name, flags=re.IGNORECASE))]  # "Boy With Luv" is a name
    return {"".join(_tokens(n)) for n in names} - {""}


def _run_of(tokens: list[str], names: set[str]) -> slice | None:
    """Where one of the names stands as whole words, however they are spaced."""
    for i in range(len(tokens)):
        for j in range(i + 1, len(tokens) + 1):
            if "".join(tokens[i:j]) in names:
                return slice(i, j)
    return None


def _scripts(text: str) -> set[str]:
    return {unicodedata.name(c, "").split(" ")[0] for c in text if c.isalpha()}


def _fits(name: str, channel_name: str, title: str, artist: str) -> int | None:
    """Whether this video is that song: None when its own title names another; else how sure the artist is: 2 named there, 1 written in
    another script there (아이유 for IU), 0 somebody else."""
    channel = "".join(_tokens(channel_name))
    singers = set().union(*map(_called, [artist, *re.split(r"\s*(?:,|&|\bx\b|\bfeat\b\.?|\bft\b\.?)\s*", artist, flags=re.IGNORECASE)]))
    parts = [part for part in re.split(r"\s+[-–—|:]\s+|[|ㅣ]", _NOISE_RE.sub(" ", _clean_title(name))) if _tokens(part)]
    band = [part for part in parts if _called(part) & (singers | {channel})]
    if len(parts) > 1 and not band:  # "band - song" is how it is mostly written; the other way round the song stands there alone
        band = [part for part in parts[1:] if _called(parts[0]) & _called(title)][:1] or parts[:1]
    songs = [part for part in parts if part not in band] or parts
    wanted, named = _called(title), False
    rest = " ".join(band)
    for part in songs:
        tokens = _tokens(part)
        for names in (singers, {channel}):  # "IU 좋은 날": the band stands before the song
            if (at := _run_of(tokens, names)) and at.stop - at.start < len(tokens) and not names & wanted:
                named |= names is singers
                del tokens[at]
        if at := _run_of(tokens, wanted):
            if not band:
                rest = " ".join(tokens[: at.start] + tokens[at.stop:])
            break
    else:
        return None
    if not singers or named or _run_of(_tokens(rest), singers) or any(name == channel or len(name) > 2 and name in channel for name in singers):
        return 2
    others = _scripts(rest or channel_name)
    return 1 if others - _scripts(artist) and not (band and others & _scripts(artist)) else 0


_SEVERAL_RE = re.compile(r"mash[ -]?up|매시업|medley|메들리", re.IGNORECASE)  # it names many songs and singers, and is none of them


def fitting(videos: list[dict], title: str, artist: str, *, by_anyone: bool = False, certain: bool = False) -> dict | None:
    """Which of these search results is this song by this artist. `by_anyone`: rather another's than none. `certain`: only one that names him."""
    if not _SEVERAL_RE.search(title):
        videos = [video for video in videos if not _SEVERAL_RE.search(video["title"])]
    fits = [(sure, video) for video in videos if (sure := _fits(video["title"], video["artist"], title, artist)) is not None and (sure or by_anyone) and (sure == 2 or not certain)]
    return max(fits, key=lambda fit: fit[0])[1] if fits else None


def playlist(mood_query: str, count: int = 6, runner=None) -> list[dict]:
    if count <= 0:
        return []
    queries = _build_queries(mood_query)
    if not queries:
        return []
    per_query = max(count * 2, 8)
    candidates: list[dict] = []
    seen_ids: set[str] = set()
    for query in queries:
        for track in search(query, limit=per_query, runner=runner):
            if track["id"] in seen_ids:
                continue
            seen_ids.add(track["id"])
            candidates.append(track)

    seen_titles: set[str] = set()
    unique: list[dict] = []
    for track in candidates:
        key = _normalize_title(track["title"]) or track["id"]
        if key in seen_titles:
            continue
        seen_titles.add(key)
        unique.append(track)

    picked: list[dict] = []
    used_artists: set[str] = set()
    for track in unique:
        if len(picked) >= count:
            break
        artist = track["artist"].lower()
        if artist in used_artists:
            continue
        picked.append(track)
        used_artists.add(artist)
    if len(picked) < count:
        picked_ids = {track["id"] for track in picked}
        for track in unique:
            if len(picked) >= count:
                break
            if track["id"] in picked_ids:
                continue
            picked.append(track)
            picked_ids.add(track["id"])
    return picked


# ------------------------------------------------------------------ albums

SHOP = "https://itunes.apple.com/"  # the American one: it finds a singer by the Korean name, too, and the Korean one tells nothing
SHOP_ALBUMS = 200  # as many as it gives
SAME_LENGTH_S = 4.0  # a recording this close to the length in the shop is that of the album, and not one from a stage
_EDITION_RE = re.compile(r"\s+-\s+(?:EP|Single|the\b.*\balbum)$", re.IGNORECASE)


def _sound(name: str) -> str:
    """The consonants of a name, so that 심플리시티 and Simplicity are nearly the same."""
    latin = re.sub(r"c(?=[eiy])", "s", name.lower())
    out = "".join(_FIRST[k // 588] + _LAST[k % 28] if 0 <= (k := ord(c) - 0xAC00) < 11172 else c for c in latin)
    bare = re.sub(r"[^a-z0-9]|[aeiouwyh]", "", out.replace("ng", "n").replace("ch", "j")).translate(str.maketrans("gdblzcqfvx", "ktprskkppk"))
    return re.sub(r"(.)\1+", r"\1", bare)


def _named_alike(title: str, name: str) -> float:
    """How surely an album the shop calls ``name`` is the one he calls ``title``: 0 to 1."""
    wanted, bare = _called(title), _EDITION_RE.sub("", name)
    if wanted & _called(bare):
        return 1.0
    if _run_of(_tokens(bare), wanted):
        return 0.9
    ours, theirs = _sound(title), _sound(bare)
    alike = difflib.SequenceMatcher(None, ours, theirs, autojunk=False).ratio() if min(len(ours), len(theirs)) > 2 else 0.0
    return alike * 0.85 if alike >= 0.8 else 0.0


def album(singer: str, title: str, choose: Callable[[list[str]], int | None] | None = None, fetch=None) -> list[dict]:
    """The songs of an album in their order, {"title", "artist", "duration_ms"}; [] when no list is known. ``choose`` is given the names of
    all the singer's albums when none of them is called so, and tells which it is."""
    fetch = fetch or _lyrics_fetch
    found = fetch(SHOP + "search?" + urlencode({"term": singer, "entity": "album", "limit": SHOP_ALBUMS, "country": "US"}))["results"]
    if not found:
        return []
    # A name in other letters is the singer's own when it comes most often; of the same letters it has to be the name.
    names, others = _called(singer), collections.Counter(one["artistName"] for one in found if not _scripts(one["artistName"]) & _scripts(singer))
    most, times = next(iter(others.most_common(1)), ("", 0))
    ours = [one for one in found if _called(one["artistName"]) & names or one["artistName"] == most and (times > 1 or len(found) == 1)]
    if not ours:
        return []
    ours.sort(key=lambda one: one["trackCount"] < 4)  # a single is often called like its album
    best = max(ours, key=lambda one: _named_alike(title, one["collectionName"]))
    if not _named_alike(title, best["collectionName"]):
        which = choose([f'{one["collectionName"]} ({one["releaseDate"][:4]}, {one["trackCount"]} songs)' for one in ours]) if choose else None
        if which is None:
            return []
        best = ours[which]
    listed = fetch(SHOP + "lookup?" + urlencode({"id": best["collectionId"], "entity": "song", "limit": SHOP_ALBUMS, "country": "US"}))["results"]
    songs = [one for one in listed if one.get("kind") == "song"]
    songs.sort(key=lambda one: (one.get("discNumber", 1), one.get("trackNumber", 0)))
    log.info("%s by %s is %s by %s: %d songs", title, singer, best["collectionName"], best["artistName"], len(songs))
    return [{"title": one["trackName"], "artist": singer, "by": one["artistName"], "duration_ms": one.get("trackTimeMillis", 0)} for one in songs]


def recording(song: dict, runner=None) -> dict | None:
    """The upload of one song of an album: the one as long as on the record, whoever has put it there."""
    videos = search(f"{song['artist']} {song['title']}", 6, runner)
    known = [video for video in videos if _fits(video["title"], video["artist"], song["title"], song["artist"]) is not None or _fits(video["title"], video["artist"], song["title"], song["by"]) is not None]
    if song["duration_ms"]:
        exact = [video for video in known if abs(video["duration_ms"] - song["duration_ms"]) <= SAME_LENGTH_S * 1000]
        if exact:
            return fitting(exact, song["title"], song["artist"], by_anyone=True) or exact[0]
    return fitting(known, song["title"], song["artist"]) or fitting(known, song["title"], song["by"])


def under_the_name(singer: str, title: str, runner=None) -> list[dict]:
    """What the singer has under the name of an album nobody has a list of: songs in the singer's own channel, or with both names in the title."""
    names, wanted = _called(singer), _called(title)
    videos = search(f"{singer} {title}", 10, runner)
    channel, times = next(iter(collections.Counter(video["artist"] for video in videos if not _scripts(video["artist"]) & _scripts(singer)).most_common(1)), ("", 0))
    return [video for video in videos if _called(video["artist"]) & names or video["artist"] == channel and times > 2  # the singer's own, in other letters
            or _run_of(_tokens(video["title"]), names) and _run_of(_tokens(video["title"]), wanted)]


def _trim_cache(cache: Path, keep: Path) -> None:
    cap = CACHE_CAP_BYTES
    entries: list[tuple[float, int, Path]] = []
    total = 0
    for path in cache.iterdir():
        try:
            if not path.is_file():
                continue
            stat = path.stat()
        except OSError:
            continue
        entries.append((stat.st_mtime, stat.st_size, path))
        total += stat.st_size
    if total <= cap:
        return
    entries.sort(key=lambda item: item[0])
    for _, size, path in entries:
        if total <= cap:
            break
        if path == keep:
            continue
        try:
            path.unlink()
        except OSError:
            continue
        total -= size


def here(track_id: str, cache_dir: str | Path = DEFAULT_CACHE_DIR) -> bool:
    """Whether this recording is in the cache."""
    return (Path(cache_dir) / f"{track_id}.m4a").exists()


def _fetch_recording(track_id: str, pattern: str, runner, cookies: Path | None) -> None:
    """One try with yt-dlp: by the helper, and by its command line when it cannot. `cookies`: as the account whose cookies are in this file,
    else as anybody. What YouTube has refused is not asked for a second way."""
    if runner is None:
        try:
            if why := _helper.ask("sign in", track_id, [pattern, str(cookies)]) if cookies else _helper.ask("fetch", track_id, pattern):
                log.info("fetch of %s took the long way: %s", track_id, why)
            return
        except SignInRequired:
            raise
        except MusicError as exc:
            log.warning("fetch of %s without the helper: %s", track_id, exc)
    signed = ["--cookies", str(cookies)] if cookies else []
    _run_ytdlp(["-f", FORMAT, "-x", "--audio-format", "m4a", *signed, "-o", pattern, f"https://www.youtube.com/watch?v={track_id}"], runner)


# The browser is asked for what it would send to YouTube, and for no cookie of Google's other sites.
_COOKIES_JS = """const task = await createTaskSpace("velody-youtube-cookies-" + Date.now());
try {
  const got = await task.page("p1").cdp("Network.getCookies", {urls: ["https://www.youtube.com"]});
  console.log("VELODY_COOKIES:" + JSON.stringify(got.cookies));
} finally {
  await task.finish({keep: []});
}
"""
_SIGN_IN_COOKIES = {"SID", "__Secure-1PSID", "__Secure-3PSID"}


def _netscape(cookies: list[dict]) -> str:
    """The cookies of a browser, as its developer tools tell them, as the file that yt-dlp reads. One that goes with the browser ends at 0."""
    rows = [(c["domain"], str(c["domain"].startswith(".")).upper(), c["path"], str(c["secure"]).upper(), str(max(0, int(c["expires"]))), c["name"], c["value"]) for c in cookies]
    return "\n".join(["# Netscape HTTP Cookie File", *sorted("\t".join(row) for row in rows)]) + "\n"


def refresh_cookies_from_mac() -> bool:
    """Puts the YouTube cookies of the browser on his Mac into ``MAC_COOKIES``. False when there are none to be had, or only those that are
    in it already. No cookie is ever logged."""
    if not (browser := shutil.which(EGO_BROWSER)):
        return False
    try:
        done = subprocess.run([browser, "nodejs"], input=_COOKIES_JS, capture_output=True, text=True, timeout=REFRESH_TIMEOUT_S)
        told = re.search(r"^VELODY_COOKIES:(.*)$", f"{done.stdout}\n{done.stderr}", re.MULTILINE)  # what a script prints comes by either
        if not told:
            log.warning("no cookies from the Mac (%d): %s", done.returncode, done.stderr.strip()[-200:])
            return False
        cookies = json.loads(told[1])
        if not _SIGN_IN_COOKIES & {c["name"] for c in cookies}:
            log.warning("no cookies from the Mac: its browser is not signed in to YouTube")
            return False
        text = _netscape(cookies)
        if MAC_COOKIES.exists() and MAC_COOKIES.read_text() == text:
            return False
        MAC_COOKIES.parent.mkdir(parents=True, exist_ok=True)
        half = MAC_COOKIES.with_suffix(f".{os.getpid()}")
        half.touch(0o600)
        half.write_text(text)
        half.replace(MAC_COOKIES)
    except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
        log.warning("no cookies from the Mac: %s", exc)
        return False
    log.info("%d cookies taken from the Mac", len(cookies))
    return True


_mac_asking = threading.Lock()
_mac_asked_at = float("-inf")
_mac_brought = 0  # how often new cookies have come from there


def _sign_ins() -> Iterator[Path]:
    """The cookies to ask YouTube with, for as long as it refuses: those that are here, the last written first; then new ones from his Mac."""
    global _mac_asked_at, _mac_brought
    before = _mac_brought
    yield from sorted((f for f in (COOKIE_FILE, MAC_COOKIES) if f.exists()), key=lambda f: f.stat().st_mtime, reverse=True)
    with _mac_asking:  # of two songs that are refused at once, the second waits for what the first one gets
        if _mac_brought == before and time.monotonic() - _mac_asked_at >= REFRESH_S:
            _mac_asked_at = time.monotonic()
            _mac_brought += refresh_cookies_from_mac()
    if _mac_brought != before:
        yield MAC_COOKIES


def _ways(sign_in: bool) -> Iterator[Path | None]:
    """As anybody (None), unless YouTube has just refused this computer and there are cookies; then as him."""
    if not (sign_in and refused() and (COOKIE_FILE.exists() or MAC_COOKIES.exists())):
        yield None
    if sign_in:
        yield from _sign_ins()


def prepare(track_id: str, cache_dir: str | Path = DEFAULT_CACHE_DIR, runner=None, sign_in: bool = True) -> Path:
    """The recording, fetched with yt-dlp when it is not in the cache. Where YouTube refuses this computer as anybody (``SignInRequired``)
    the song is asked for with his YouTube cookies, those he has exported or those of his Mac, and for ``REFUSED_S`` so are the next ones.
    ``sign_in`` False: as anybody only, as for a night of learning, which asks for so much that it must not be as him."""
    if not isinstance(track_id, str) or not _TRACK_ID_RE.fullmatch(track_id):
        raise ValueError(f"invalid track id: {track_id!r}")
    cache = Path(cache_dir)
    cache.mkdir(parents=True, exist_ok=True)
    target = cache / f"{track_id}.m4a"
    if target.exists():
        os.utime(target, (time.time(), target.stat().st_mtime))  # opened now, but as old as it was: a day after it was fetched it goes (tools/stage/tidy.py)
        _trim_cache(cache, keep=target)
        return target
    pattern = str(cache / f"{track_id}.%(ext)s")
    refusal: SignInRequired | None = None
    for cookies in _ways(sign_in):
        if cookies and refusal and not refusal.signed:
            log.warning("YouTube refuses this computer as anybody: %s is asked for signed in", track_id)
        try:
            _fetch_recording(track_id, pattern, runner, cookies)
            break
        except SignInRequired as why:
            refusal = SignInRequired(f"{why} (signed in with {cookies.name})", signed=True) if cookies else why
    else:
        raise refusal
    if not target.exists():
        raise MusicError(f"yt-dlp did not produce {target.name}")
    os.utime(target, None)
    _trim_cache(cache, keep=target)
    return target


def _clean_title(title: str) -> str:
    cleaned = title or ""
    cleaned = re.sub(r"\(\s*(?:feat|ft)\.?[^)]*\)", " ", cleaned, flags=re.IGNORECASE)
    cleaned = re.sub(r"\[\s*(?:feat|ft)\.?[^\]]*\]", " ", cleaned, flags=re.IGNORECASE)
    cleaned = re.sub(r"\b(?:feat|ft)\.?\s+.*$", " ", cleaned, flags=re.IGNORECASE)
    noise = (
        r"official|audio|video|m/v|\bmv\b|lyrics?|가사|performance|dance|practice|"
        r"choreography|teaser|color coded|\blive\b|han/rom/eng|rom/eng|kor/eng"
    )
    cleaned = re.sub(rf"[\(\[][^\)\]]*(?:{noise})[^\)\]]*[\)\]]", " ", cleaned, flags=re.IGNORECASE)
    cleaned = re.sub(
        r"\b(?:official audio|official video|official mv|music video|lyrics?|m/v|mv)\b",
        " ",
        cleaned,
        flags=re.IGNORECASE,
    )
    cleaned = re.sub(r"가사", " ", cleaned)
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    return cleaned.strip(" -–—|").strip()


_LABEL = (r"(?:(?:pre|post)[\s-]*)?(?:verse|chorus|hook|bridge|break|drop|intro|outro|interlude|refrain|instrumental|solo|rap|part)"
          r"|전주|간주|후주|후렴|벌스|코러스|브릿지|인트로|아웃트로")
_BRACKETED_RE = re.compile(r"^[\[【<][^\]】>]*[\]】>][:.]?$")
_LABEL_RE = re.compile(rf"^(?:\((?:{_LABEL})\b[^)]*\)|(?:{_LABEL})(?:\s*\d+\s*:?|\s*:)(?:\s*[x×]\s*\d+)?"
                       r"|(?:pre|post)[\s-]*chorus|chorus|verse|outro|interlude|refrain|instrumental|전주|간주|후주|후렴)$", re.IGNORECASE)
_CREDIT_RE = re.compile(r"^(?:작사|작곡|편곡|노래|가수|lyrics?|music|composed|written|produced|arranged)\s*(?:by)?\s*[:：]", re.IGNORECASE)
_LINKED_LINE_RE = re.compile(r"\[([^\]]+)\]\(https?://genius\.com/\d[^)]*\)")  # a line of lyrics that somebody has explained


def _lyric(line: str) -> str:
    """A line as it is sung: without the markup it was published in. Empty when nobody sings it: a section label, a credit."""
    text = re.sub(r"\\([\[\]()*_#.!-])", r"\1", line).strip()
    text = _LINKED_LINE_RE.sub(r"\1", text)
    text = re.sub(r"(?<!\w)[*_]{1,3}|[*_]{1,3}(?!\w)|</?(?:b|i|em|strong|br)\s*/?>", "", text)
    text = re.sub(r"\s+", " ", re.sub(r"^\s*\[[^\]]{1,20}\]\s*(?=\w)", "", text)).strip()  # nor who sings it
    if not re.search(r"\w", text) or _BRACKETED_RE.match(text) or _LABEL_RE.match(text) or _CREDIT_RE.match(text):
        return ""
    return text


def _lrclib_get_url(title: str, artist: str, duration_ms: int) -> str:
    params = {"track_name": title, "artist_name": artist}
    if isinstance(duration_ms, (int, float)) and duration_ms > 0:
        params["duration"] = str(int(round(duration_ms / 1000)))
    return "https://lrclib.net/api/get?" + urlencode(params)


def parse_lrc(text: str) -> list[dict]:
    lines: list[dict] = []
    for raw in (text or "").splitlines():
        raw = raw.strip()
        if not raw:
            continue
        match = _LRC_LINE_RE.match(raw)
        if not match:
            continue
        tags, lyric = match.group(1), _lyric(match.group(2))
        if not lyric:
            continue
        for tag in _LRC_TAG_RE.finditer(tags):
            minutes = int(tag.group(1))
            seconds = int(tag.group(2))
            fraction = tag.group(3)
            if fraction:
                frac_seconds = int(fraction) / (10 ** len(fraction))
            else:
                frac_seconds = 0.0
            t_ms = int(round((minutes * 60 + seconds + frac_seconds) * 1000))
            lines.append({"t_ms": t_ms, "text": lyric})
    lines.sort(key=lambda item: item["t_ms"])
    return lines


def _lyrics_fetch(url: str):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.loads(response.read().decode("utf-8"))


def _plain_lyric_lines(text: str) -> list[str]:
    lines: list[str] = []
    for raw in (text or "").splitlines():
        line = raw.strip()
        if not line:
            continue
        match = _LRC_LINE_RE.match(line)
        if match:
            line = match.group(2)
        elif _LRC_META_RE.match(line):
            continue
        if line := _lyric(line):
            lines.append(line)
    return lines


def _apart(name: str) -> list[str]:
    """A name that is written twice, "아일릿 (ILLIT)": without the brackets, and what is in them."""
    inner = [part.strip() for part in re.findall(r"[(\[]([^)\]]+)[)\]]", name)]
    outer = re.sub(r"\s*[(\[][^)\]]*[)\]]\s*", " ", name).strip()
    return [part for part in (outer, *inner) if part and part != name]


def _lyric_candidates(title: str, artist: str) -> list[tuple[str, str]]:
    """(title, artist) pairs to try: the upload's own, then the title and the artist that an upload's title is made of."""
    clean_title = _clean_title(title) or (title or "").strip()
    clean_artist = _clean_artist(artist)
    pairs = [(clean_title, clean_artist)]
    quoted = re.fullmatch(r"(.+?)\s+['‘\"“](.+)['’\"”]", clean_title)
    if " - " in clean_title:
        left, right = (part.strip() for part in clean_title.split(" - ", 1))
    else:
        left, right = quoted.groups() if quoted else ("", "")
    if left and right:
        pairs += [(right, left), *((right, name) for name in _apart(left)), *((name, _apart(left)[0] if _apart(left) else left) for name in _apart(right))]
        if not quoted:
            pairs.append((left, right))
    else:
        pairs += [(name, clean_artist) for name in _apart(clean_title)]
    return list(dict.fromkeys(pair for pair in pairs if pair[0]))[:LYRIC_NAMES]


def _web_lyric_identity(title: str, artist: str) -> tuple[str, str]:
    candidates = _lyric_candidates(title, artist)
    for clean_title, clean_artist in candidates:
        if " - " not in clean_title:
            return clean_title, clean_artist
    if candidates:
        return candidates[0]
    return (title or "").strip(), (artist or "").strip()


SEARCH_MCP_URL = "https://search.parallel.ai/mcp"
SEARCH_TIMEOUT_S = 10
SEARCH_RESULTS = 6
SEARCH_REFERENCE_MAX_CHARS = 12000
_SEARCH_SESSION_ID = uuid.uuid4().hex
_search_rests = 0.0  # until when its free quota is used up


def _lyrics_search_query(title: str, artist: str) -> str:
    """Deterministic web search query: title, artist, then the Korean word for lyrics."""
    return " ".join(part for part in ((title or "").strip(), (artist or "").strip(), "가사") if part)


def _lyrics_search_queries(title: str, artist: str) -> list[str]:
    """Query variants to try in order until one returns a web reference. Capped at three."""
    clean_title = (title or "").strip()
    clean_artist = (artist or "").strip()
    variants = [
        _lyrics_search_query(title, artist),
        " ".join(part for part in (clean_title, clean_artist, "lyrics") if part),
        " ".join(part for part in (clean_artist, clean_title) if part),
    ]
    queries: list[str] = []
    for query in variants:
        if query and query not in queries:
            queries.append(query)
        if len(queries) == 3:
            break
    return queries


def _search_reference(title: str, artist: str, search) -> str:
    """Try query variants in order until a non-empty reference is returned. Never raises."""
    for query in _lyrics_search_queries(title, artist):
        try:
            reference = search(query)
        except Exception as exc:
            log.info("no reference for the lyrics: %s", type(exc).__name__)
            continue
        if isinstance(reference, str) and reference.strip():
            return reference
    return ""

def _search_lyrics(query: str) -> str:
    """Search the live web for lyric pages and join their excerpts into one reference text. Never raises."""
    global _search_rests
    if time.monotonic() < _search_rests:
        return ""
    try:
        body = json.dumps({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "web_search",
                "arguments": {
                    "objective": f"official lyrics: {query}",
                    "search_queries": [query],
                    "session_id": _SEARCH_SESSION_ID,
                },
            },
        }).encode("utf-8")
        request = urllib.request.Request(SEARCH_MCP_URL, data=body, headers={
            "Accept": "application/json, text/event-stream",
            "Content-Type": "application/json",
            "User-Agent": USER_AGENT,
        })
        try:
            with urllib.request.urlopen(request, timeout=SEARCH_TIMEOUT_S) as response:
                found = json.loads(response.read().decode("utf-8"))
        except urllib.error.HTTPError as why:
            if why.code == 429 and time.monotonic() >= _search_rests:
                rest = int(why.headers.get("Retry-After") or 600)
                _search_rests = time.monotonic() + rest
                log.warning("the web search for lyrics rests until %s: rate limit", time.strftime("%H:%M", time.localtime(time.time() + rest)))
            return ""
        if not isinstance(found, dict) or "error" in found:
            return ""
        result = found.get("result")
        if not isinstance(result, dict) or result.get("isError"):
            return ""
        content = result.get("content")
        if not isinstance(content, list) or not content or not isinstance(content[0], dict):
            return ""
        payload = json.loads(str(content[0].get("text") or ""))
        pages = payload.get("results") if isinstance(payload, dict) else None
        if not isinstance(pages, list):
            return ""
        parts: list[str] = []
        for page in pages[:SEARCH_RESULTS]:
            if not isinstance(page, dict):
                continue
            title = str(page.get("title") or "").strip()
            url = str(page.get("url") or "").strip()
            excerpts = page.get("excerpts")
            excerpt_text = "\n".join(str(item) for item in excerpts) if isinstance(excerpts, list) else str(excerpts or "")
            chunk = "\n".join(part for part in (title, url, excerpt_text.strip()) if part)
            if chunk:
                parts.append(chunk)
        joined = "\n\n".join(parts)
        return joined[:SEARCH_REFERENCE_MAX_CHARS]
    except Exception as exc:
        log.warning("the web search for lyrics brought nothing: %s", type(exc).__name__)
        return ""


_LYRICS_HEADING_RE = re.compile(r"^(?:#+\s*)?(?:가사|lyrics)\s*:?$|^#+\s*(?:가사|lyrics)\b|^#+.*\blyrics$|\s가사$", re.IGNORECASE)
_DURATION_META_RE = re.compile(r"\s-\s*\d{1,2}:\d{2}\s*$")
_RESULT_HEADER_RE = re.compile(r"\s-\s(?:지니|Genie|멜론|Melon|벅스|Bugs|FLO)(?:\s|$)", re.IGNORECASE)
_MZ_TAG_RE = re.compile(r"</?\s*MZ\s*>|\[/?\s*MZ\s*\]", re.IGNORECASE)
WEB_LINES = 4  # fewer are a snippet, not the words of a song
_BRACKET_RE = re.compile(r"[(\[]([^()\[\]]+)[)\]]")
_BESIDE_RE = re.compile(r"\b(?:english|japanese|korean|chinese|translation|romanized|romanisation|colou?r|coded|ver(?:sion)?|remix|instrumental|karaoke|speed|slowed)\b"
                        r"|번역|발음|리믹스|노래방", re.IGNORECASE)  # what stands in brackets beside a song's name, and is no name


def _is_lyrics_boilerplate(line: str) -> bool:
    """What stands between the lyrics on a web page and is none of them."""
    text = line.strip()
    return bool(not text or text.startswith(("```", "* ")) or re.search(r"http|\]\(", _LINKED_LINE_RE.sub("", text)) or _DURATION_META_RE.search(text)
                or "가사" in text or "프린트" in text or "[전체선택]" in text or text.upper() == "MZ"
                or re.match(r"sign in to view|advertisement\b|you might also like|\d+ ?embed$", text, re.IGNORECASE))


def _lyrics_from_reference(reference: str, names: set[str] = frozenset()) -> list[list[str]]:
    """The lyrics in the excerpts of web pages, page by page. A page counts only when its title or a heading on it is one of the
    `names` of the song: a search for a song that nobody knows brings others by the same artist."""
    rows = [row.strip() for row in (reference or "").splitlines()]
    found: list[list[str]] = []
    block: list[str] | None = None  # the page's own, from its heading on
    ours = True
    for index, text in enumerate(rows):
        if not text:
            continue
        titled = next(filter(None, rows[index + 1:]), "").startswith("http")  # here another page begins
        if names and (titled or text.startswith("#")):
            ours = _run_of(_tokens(text), names) is not None or ours and not titled
        if _LYRICS_HEADING_RE.search(text) and not titled:
            if not block and ours:
                found.append(block := [])
            continue
        if block is None:
            continue
        if titled or block and (text.startswith("#") or _RESULT_HEADER_RE.search(text)):
            block = None  # the next page, or what follows the lyrics on this one
        elif not _is_lyrics_boilerplate(text) and not text.startswith("#") and (line := _lyric(_MZ_TAG_RE.sub("", text))):
            title = not block and re.fullmatch(r"[*_]*[\"“].*[\"”][*_]*", text)  # in quotes above the first line
            if not title:
                block.append(line)
    return [block for block in found if len(block) >= WEB_LINES]


def _read_lyrics(title: str, artist: str, reference: str) -> list[str]:
    """The lyrics in excerpts that have no headings, read out by the fast model. Never raises."""
    try:
        import model_choice

        song = f"{title} - {artist}".strip(" -")
        result = model_choice.ask(
            model_choice.chosen("lyrics"),
            [
                {
                    "role": "system",
                    "content": (
                        "You extract song lyrics from web evidence. "
                        "Respond with exactly one JSON object {\"lines\": [...]} and nothing else."
                    ),
                },
                {
                    "role": "user",
                    "content": (
                        f"Extract the full lyrics of the song {song} in order from the web search excerpts below. "
                        "Use ONLY the excerpts as evidence. Return JSON {\"lines\": [...]} with one lyric line per string; "
                        f"an empty list when they are not there.\n\nWeb search excerpts:\n{reference}"
                    ),
                },
            ],
            2400,
            "low",
            timeout=15,
        )
        lines = json.loads(result)["lines"]
        return [line for item in lines if (line := _lyric(item))] if isinstance(lines, list) else []
    except Exception as exc:
        log.warning("no model took the lyrics out of the web pages: %s", type(exc).__name__)
        return []


# ------------------------------------------------------------------ the lyrics of a song: who has them, and who agrees

LYRIC_NAMES = 6  # so many ways to call a song are tried
OTHER_NAMES = 2  # so many other names of a song, as the web's pages give them, is the store asked under
SOURCES_S = 4.0  # what has not answered by then is not waited for, if there are lyrics already
OTHERS_S = 15.0  # the same for the look-up of other lyrics, while the song is playing
AGREE = 0.7  # of their text two versions of the same words have in common, however they break their lines; other songs below 0.1
ROMANISED = 0.55  # so much of its consonants a romanisation has in common with the original, measured 0.74 to 0.78; other songs up to 0.37
SUBTITLES = 3  # languages of a video's own subtitles that are looked at
_OWN_SCRIPT_RE = re.compile(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7a3\u0400-\u04ff\u0e00-\u0e7f]")
_SCRIPTS = (("Hangul", re.compile(r"[\uac00-\ud7a3]")), ("kana", re.compile(r"[\u3040-\u30ff]")), ("Han", re.compile(r"[\u3400-\u9fff]")))
_FIRST = "k k n t t r m p p s s  j j j k t p h".split(" ")  # Hangul consonants as a romanisation has them, whatever its system
_LAST = " k k k n n n t r r r r r r r r m p p s s n j j k t p ".split(" ")
_KOREAN_WORDS = re.compile(r"\b(?:neun|eun|eul|reul|geu|nae|naega|neo|neoui|neol|nan|naui|uri|modeun|hana|jigeum|eopseo|\w*(?:eo|eu|ae)\w*(?:neun|eul|reul|go|ji|seo|ge|yo|da)|"
                           r"\w{2,}(?:haneun|hago|eoyo|jima|neun|reul|ege|jana|eoseo|eojin|gesseo))\b")
_JAPANESE_WORDS = re.compile(r"\b(?:wa|wo|ga|ni|kimi|boku|watashi|kokoro|sora|yume|\w+(?:nai|teru|tai|kara|masu|shite))\b")
_ENGLISH_WORDS = re.compile(r"\b(?:the|and|you|your|to|i'm|my|it's|in|of|is|that|we|for|don't|can't|with|all|know|but|just|this|what|like)\b")


@dataclasses.dataclass
class Version:
    """The words of a song as one contributor has written them; `copies` have the same letter by letter and count as one."""
    by: str  # "LRCLIB", "the web", "the video", "its subtitles"
    gap: float  # seconds by which their recording differs in length from this one
    lines: list[dict]
    copies: int = 1

    @functools.cached_property
    def bare(self) -> str:
        return "".join(map(_bare, self.lines))

    @functools.cached_property
    def shingles(self) -> set[str]:
        return {self.bare[i:i + 5] for i in range(max(1, len(self.bare) - 4))}

    @functools.cached_property
    def own(self) -> bool:
        """Whether a good part of the lines is in letters that a romanisation does not have."""
        return sum(1 for line in self.lines if _OWN_SCRIPT_RE.search(line["text"])) >= 0.3 * len(self.lines)

    @functools.cached_property
    def sounds(self) -> set[str]:
        """Its consonants in threes, as a romanisation of it would have them. Han says nothing about its sound."""
        out: list[str] = []
        for c in "".join(line["text"].lower() for line in self.lines if not self.own or _OWN_SCRIPT_RE.search(line["text"])):
            k = ord(c) - 0xAC00
            if 0 <= k < 11172:
                first = _FIRST[k // 588]
                if first and out and out[-1][-1:] in ("s", "j"):  # 맛 is mat, 맛이 is masi
                    out[-1] = out[-1][:-1] + "t"
                out.append(first + " " + _LAST[k % 28])
            elif "\u3040" <= c <= "\u30ff":
                out.append(unicodedata.name(c, "").rpartition(" ")[2].lower())
            elif c.isascii() and c.isalpha():
                out.append(c)
        text = re.sub(r"[aeiouwyh\s]", "", "".join(out).replace("ng", "n").replace("ch", "j")).translate(str.maketrans("gdblzcq", "ktprskk"))
        text = re.sub(r"(.)\1+", r"\1", text)
        return {text[i:i + 4] for i in range(len(text) - 3)}

    @property
    def timed(self) -> bool:
        return "t_ms" in self.lines[0]


class Lyrics(list):
    """The lines of a song. `check` tells what speaks for them: {"by": [...], "agreement", "confirmed", "script"}."""

    def __init__(self, lines: list[dict], check: dict):
        super().__init__(lines)
        self.check = check


def _bare(line: dict) -> str:
    return re.sub(r"[\W_]", "", line["text"].lower())


def _overlap(one: set, other: set, whole=max) -> float:
    return len(one & other) / max(1, whole(len(one), len(other)))


def _agreement(one: Version, other: Version) -> float:
    return _overlap(one.shingles, other.shingles)


def _romanised(lines: list[dict]) -> bool:
    """Whether these Latin letters are Korean or Japanese: of the lines without English at least a quarter have such words, in 16 songs
    of seven other languages none."""
    rest = [text for line in lines if not _ENGLISH_WORDS.search(text := line["text"].lower().replace("’", "'"))]
    return len(rest) >= 4 and any(sum(1 for text in rest if words.search(text)) >= 0.2 * len(rest) for words in (_KOREAN_WORDS, _JAPANESE_WORDS))


def _native(versions: list[Version]) -> bool | None:
    """Whether the song is sung in a language with letters of its own. Where some have it in Latin letters too, that is a romanisation
    if it sounds the same, and otherwise the few have a translation of what the many have. None: only a romanisation is known."""
    own, latin = [v for v in versions if v.own], [v for v in versions if not v.own]
    if own and latin and not any(_overlap(a.sounds, b.sounds, min) >= ROMANISED for a in own for b in latin):
        return sum(v.copies for v in own) > sum(v.copies for v in latin)
    return True if own else None if latin and all(_romanised(v.lines) for v in latin) else False


def _majority(version: Version, others: list[Version]) -> list[dict]:
    """Its lines, each as most of these versions have it."""
    lines = [dict(line) for line in version.lines]
    mine = [_bare(line) for line in lines]
    votes = [collections.Counter({text: 1}) for text in mine]
    spelt = [{} for _ in lines]
    for other in others:
        theirs = [_bare(line) for line in other.lines]
        for what, a, b, c, d in difflib.SequenceMatcher(None, mine, theirs, autojunk=False).get_opcodes():
            if what == "equal" or what == "replace" and b - a == d - c:
                for i, j in zip(range(a, b), range(c, d)):
                    votes[i][theirs[j]] += 1
                    spelt[i].setdefault(theirs[j], other.lines[j]["text"])
    for line, own, count, texts in zip(lines, mine, votes, spelt):
        text, most = count.most_common(1)[0]
        if most > count[own]:
            line["text"] = texts[text]
    return lines


def _agreed(found: list[Version], missing: tuple[str, ...] = ()) -> list[Lyrics]:
    """What was found as the different words it is, the best first: confirmed by a second hand, then with times, then of the same length."""
    different: dict[str, Version] = {}
    for version in sorted(found, key=lambda v: (not v.timed, v.gap)):
        if version.bare in different:
            different[version.bare].copies += version.copies
        else:
            different[version.bare] = dataclasses.replace(version)
    versions = list(different.values())
    native = _native([v for v in versions if v.by == "LRCLIB"] or versions)
    if native is None:
        native = True  # its romanisation is not what he can read; the web or the video may have the words themselves
        log.info("only a romanisation is known: %s", versions[0].lines[0]["text"])
    versions = [v for v in versions if v.own == native]
    friends = {id(v): [w for w in versions if w is not v and _agreement(v, w) >= AGREE] for v in versions}

    def rank(v: Version) -> tuple:
        return not friends[id(v)], v.gap > 15, not v.timed, v.gap > 3, -v.copies - sum(w.copies for w in friends[id(v)]), v.gap

    best: list[Lyrics] = []
    taken: list[Version] = []
    for version in sorted(versions, key=rank):
        if any(_agreement(version, known) >= AGREE for known in taken):
            continue
        taken.append(version)
        alike = [version, *friends[id(version)]]
        by = collections.Counter({name: sum(1 for v in alike if v.by == name) for name in dict.fromkeys(v.by for v in alike)})
        lines = _majority(version, alike[1:])
        script = next((name for name, letters in _SCRIPTS if any(letters.search(line["text"]) for line in lines)), "Latin")
        best.append(Lyrics(lines, {
            "by": [f"{name} x{n}" if n > 1 else name for name, n in by.items()], "confirmed": len(alike) > 1, "script": script,
            "agreement": round(max((_agreement(version, v) for v in alike[1:]), default=0.0), 2)}))
    return best


def _lrclib(fetch, url: str, duration_ms: int, names: set[str]) -> list[Version]:
    items = fetch(url)
    found = []
    for item in items if isinstance(items, list) else [items]:
        if not isinstance(item, dict) or names and item.get("trackName") and not _run_of(_tokens(item["trackName"]), names):
            continue
        length = item.get("duration")
        gap = abs(length - duration_ms / 1000) if duration_ms and isinstance(length, (int, float)) else 0.0
        lines = parse_lrc(item.get("syncedLyrics") or "") or [{"text": line} for line in _plain_lyric_lines(item.get("plainLyrics") or "")]
        if lines:
            found.append(Version("LRCLIB", gap, lines))
    return found


def _store(title: str, artist: str, duration_ms: int, fetch) -> list[Version]:
    """What LRCLIB has under every way the song may be called, all asked at once: by the exact name, and by search."""
    candidates = _lyric_candidates(title, artist)
    names = set().union(*(_called(name) for name, _ in candidates))
    asked = [_lrclib_get_url(name, by, duration_ms) for name, by in candidates]
    asked += ["https://lrclib.net/api/search?" + urlencode({"q": f"{name} {by}".strip()}) for name, by in candidates]
    if not asked:
        return []
    pool = ThreadPoolExecutor(len(asked), "lyrics")
    waiting = {pool.submit(_lrclib, fetch, url, duration_ms, names) for url in asked}
    found: list[Version] = []
    end = time.monotonic() + SOURCES_S
    try:
        while waiting:
            done, waiting = wait(waiting, max(0.0, end - time.monotonic()) if found else None, FIRST_COMPLETED)
            if not done:
                break
            found += [version for one in done if one.exception() is None for version in one.result()]
    finally:
        pool.shutdown(wait=False, cancel_futures=True)
    return found


def _otherwise(page: str, names: set[str], artist: str) -> list[str]:
    """What else the song is called, as the titles of the web's pages write it: "체포하겠어 (You’re Under Arrest)" has it in brackets right
    beside the song's own name. Nothing else in brackets: not a language or "lyrics", nor the singer's other name, which stands right
    after the singer: "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)’", "Red Velvet (레드벨벳) (レッドベルベット) Psycho (사이코)"."""
    singer = _called(artist)
    rows = [row.strip() for row in page.splitlines() if row.strip()]
    out: dict[str, str] = {}
    for n, title in enumerate(rows[:-1]):
        if not rows[n + 1].startswith("http"):  # the title of a page has its address after it
            continue
        band = re.split(r"\s+[-–—]\s+", title, maxsplit=1)[0]
        theirs = singer | (_called(band) if band != title and not _run_of(_tokens(band), names) else set())
        groups = list(_BRACKET_RE.finditer(title))
        for k, m in enumerate(groups):
            first = k
            while first and not _tokens(title[groups[first - 1].end(): groups[first].start()]):  # brackets that follow one another
                first -= 1
            before = title[groups[first - 1].end() if first else 0: m.start()]  # with the brackets the song's own name may stand in
            after = title[m.end(): groups[k + 1].start() if k + 1 < len(groups) else len(title)]
            if not any(_run_of(_tokens(part), names) for part in (before, after)):  # only right beside the song's own name
                continue
            other = _NOISE_RE.sub(" ", m[1]).strip(" -–—|:,.!?#'\"“”‘’")
            if not _tokens(other) or _BESIDE_RE.search(other) or any(_run_of(_tokens(other), known) for known in (names, theirs)):
                continue
            head = _tokens(title[: groups[first].start()])
            named = any(_run_of(_tokens(g[1]), names) for g in groups[first: k + 1])  # brackets that hold the song's own name are its names
            if not named and any((run := _run_of(head[-j:], singer)) and run.stop == j for j in range(1, min(len(head), 4) + 1)):
                continue  # the singer's other name: it stands right after the singer
            out.setdefault("".join(_tokens(other)), other)
    return list(out.values())[:OTHER_NAMES]


def _web(title: str, artist: str, search, read, fetch=None, duration_ms: int = 0) -> list[Version]:
    """What the web has. With `fetch`, too what the store has under another name the web's pages give the song: one that has "체포하겠어" only
    as "You’re Under Arrest" is asked under that (2026-12-26)."""
    name, by = _web_lyric_identity(title, artist)
    page = _search_reference(name, by, search)
    names = set().union(*(_called(called) for called, _ in _lyric_candidates(title, artist)))
    texts = _lyrics_from_reference(page, names)
    if not texts and page and (lines := read(name, by, page)):  # a model reads them: that takes seconds
        texts = [lines]
    found = [Version("the web", 0.0, [{"text": line} for line in lines]) for lines in texts]
    if others := _otherwise(page, names, by) if fetch else []:
        pool = ThreadPoolExecutor(len(others), "lyrics")
        waiting = {pool.submit(_store, other, by, duration_ms, fetch) for other in others}
        wait(waiting, SOURCES_S if found else None)  # what the web has is not held back for long by a store that does not answer
        pool.shutdown(wait=False, cancel_futures=True)
        found += [version for one in waiting if one.done() and one.exception() is None for version in one.result()]
    return found


def _video(track_id: str, runner, fetch) -> list[Version]:
    """The words that stand under the video itself, and the subtitles that somebody has written for it; never automatic ones."""
    info = json.loads(_run_ytdlp(["--skip-download", "--dump-single-json", f"https://www.youtube.com/watch?v={track_id}"], runner))
    found = [Version("the video", 0.0, [{"text": line} for line in lines]) for lines in _lyrics_from_reference(info.get("description") or "")]
    subtitles = {tongue: kinds for tongue, kinds in (info.get("subtitles") or {}).items() if tongue != "live_chat"}
    for tongue in sorted(subtitles, key=lambda t: (t != info.get("language"), t[:2] not in ("ko", "ja", "en")))[:SUBTITLES]:
        url = next((kind["url"] for kind in subtitles[tongue] if kind.get("ext") == "json3"), None)
        if not url:
            continue
        lines = []
        for event in (fetch(url) or {}).get("events", []):
            for row in "".join(part.get("utf8", "") for part in event.get("segs") or []).splitlines():
                if text := _lyric(row):
                    lines.append({"t_ms": event["tStartMs"], "text": text})
        if len(lines) >= WEB_LINES:
            found.append(Version("its subtitles", 0.0, lines))
    return found


def lyrics(title: str, artist: str, duration_ms: int, fetch=None, *, search=None, read=None) -> Lyrics | None:
    """The words of a song as {"text"} and, where they are known, their times as {"t_ms"}; what speaks for them is in their `check`.
    The web is asked only for what LRCLIB does not have: its search has a small quota. Its pages may tell under what other name
    LRCLIB has the song after all."""
    if fetch is None:
        fetch, search = _lyrics_fetch, search or _search_lyrics
    best = _agreed(_store(title, artist, duration_ms, fetch))
    if not best and search:
        best = _agreed(_web(title, artist, search, read or _read_lyrics, fetch, duration_ms))
    return best[0] if best else None


def other_lyrics(track: dict, wrong: list[list[dict]], fetch=None, *, search=None, read=None, runner=None,
                 doubted: list[list[dict]] = ()) -> tuple[list[Lyrics], list[str]]:
    """For a recording of which `wrong` is not what is sung: what the video says itself, and what is known under its own name and the
    song's. And which sources could not be asked, so that it is worth trying again. `doubted`: words of one hand that the ear refused only
    by its stricter bar (align.py ORDER); of these, what two hands have written alike comes too, for the ear to hear by theirs (AGREED)."""
    video = track["video"]
    if fetch is None:
        fetch, search = _lyrics_fetch, search or _search_lyrics
    names = dict.fromkeys([(video["title"], video["channel"]), (track["title"], track.get("artist", ""))])
    pool = ThreadPoolExecutor(2 + len(names), "lyrics")
    asked = {"the video": [pool.submit(_video, track["id"], runner, fetch)],
             "LRCLIB": [pool.submit(_store, title, artist, track.get("duration_ms", 0), fetch) for title, artist in names]}
    if search:
        asked["the web"] = [pool.submit(_web, video["title"], video["channel"], search, read or _read_lyrics, fetch, track.get("duration_ms", 0))]
    wait([one for some in asked.values() for one in some], OTHERS_S)
    pool.shutdown(wait=False, cancel_futures=True)
    silent = [name for name, some in asked.items() if any(not one.done() or one.exception() for one in some)]
    if time.monotonic() < _search_rests and search:
        silent.append("the web")
    found = [version for some in asked.values() for one in some if one.done() and not one.exception() for version in one.result()]
    known = [Version("", 0.0, lines) for lines in wrong if lines]
    doubted = [Version("", 0.0, lines) for lines in doubted if lines]

    def welcome(lines: Lyrics) -> bool:
        mine = Version("", 0.0, lines)
        return not any(_agreement(mine, old) >= AGREE for old in known) and (
            lines.check["confirmed"] or not any(_agreement(mine, old) >= AGREE for old in doubted))

    others = [lines for lines in _agreed(found) if welcome(lines)]
    others.sort(key=lambda lines: not {"the video", "its subtitles"} & {by.partition(" x")[0] for by in lines.check["by"]})
    return others, silent


if __name__ == "__main__" and sys.argv[1:] == ["helper"]:
    _help()
