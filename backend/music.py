"""Music search, playlist building, caching and synced lyrics."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import urllib.request
import uuid
from pathlib import Path
from urllib.parse import urlencode

DEFAULT_CACHE_DIR = Path.home() / ".local/share/velody/music"
CACHE_CAP_BYTES = 2 * 1024**3
USER_AGENT = "velody/1.0"
TIMEOUT_S = 120

_TRACK_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
_HANGUL_RE = re.compile(r"[가-힣]")
_LRC_LINE_RE = re.compile(r"^((?:\[\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?\])+)\s*(.*)$")
_LRC_TAG_RE = re.compile(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]")
_LRC_META_RE = re.compile(r"^\[[A-Za-z]{1,10}:[^\]]*\]$")
_TOPIC_RE = re.compile(r"\s*-\s*topic\s*$", re.IGNORECASE)


class MusicError(RuntimeError):
    """Raised when yt-dlp or an audio conversion fails."""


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
        except MusicError:
            raise
        except Exception as exc:
            raise MusicError(f"yt-dlp failed: {exc}") from exc
    else:
        try:
            proc = subprocess.run(
                [_ytdlp_bin(), *args],
                capture_output=True,
                text=True,
                timeout=TIMEOUT_S,
            )
        except Exception as exc:
            raise MusicError(f"yt-dlp could not run: {exc}") from exc
        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout or "").strip()[:500]
            raise MusicError(f"yt-dlp failed ({proc.returncode}): {detail}")
        result = proc.stdout
    if hasattr(result, "stdout"):
        result = result.stdout
    if isinstance(result, bytes):
        result = result.decode("utf-8", "replace")
    if not isinstance(result, str):
        raise MusicError("yt-dlp runner returned no output")
    return result


def _clean_artist(name: str) -> str:
    cleaned = _TOPIC_RE.sub("", (name or "").strip()).strip()
    return cleaned or "Unknown"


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
    if "official" in title and "official audio" not in title:
        score += 1
    duration = entry.get("duration")
    if isinstance(duration, (int, float)) and duration > 0:
        score += 2 if 90 <= duration <= 480 else -2
    uploader = str(entry.get("uploader") or entry.get("channel") or "")
    if uploader.lower().rstrip().endswith("- topic"):
        score += 1
    return score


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
    raw = _run_ytdlp(["--flat-playlist", "--dump-single-json", f"ytsearch{limit}:{query}"], runner)
    ranked = []
    for index, entry in enumerate(_parse_entries(raw)):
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


def prepare(track_id: str, cache_dir: str | Path = DEFAULT_CACHE_DIR, runner=None) -> Path:
    if not isinstance(track_id, str) or not _TRACK_ID_RE.fullmatch(track_id):
        raise ValueError(f"invalid track id: {track_id!r}")
    cache = Path(cache_dir)
    cache.mkdir(parents=True, exist_ok=True)
    target = cache / f"{track_id}.m4a"
    if target.exists():
        os.utime(target, None)
        _trim_cache(cache, keep=target)
        return target
    pattern = str(cache / f"{track_id}.%(ext)s")
    args = [
        "-x",
        "--audio-format",
        "m4a",
        "-o",
        pattern,
        f"https://www.youtube.com/watch?v={track_id}",
    ]
    _run_ytdlp(args, runner)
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


def _lrclib_get_url(title: str, artist: str, duration_ms: int) -> str:
    params = {"track_name": title, "artist_name": artist}
    if isinstance(duration_ms, (int, float)) and duration_ms > 0:
        params["duration"] = str(int(round(duration_ms / 1000)))
    return "https://lrclib.net/api/get?" + urlencode(params)


def _pick_search_result(results: list, duration_ms: int, field: str = "syncedLyrics") -> dict | None:
    target_s = duration_ms / 1000.0 if isinstance(duration_ms, (int, float)) and duration_ms > 0 else None
    best: tuple[float, dict] | None = None
    for item in results:
        if not isinstance(item, dict):
            continue
        lrc = item.get(field)
        if not isinstance(lrc, str) or not lrc.strip():
            continue
        duration = item.get("duration")
        if target_s is not None and isinstance(duration, (int, float)):
            distance = abs(float(duration) - target_s)
        else:
            distance = float("inf")
        if best is None or distance < best[0]:
            best = (distance, item)
    return best[1] if best else None


def parse_lrc(text: str) -> list[dict]:
    lines: list[dict] = []
    for raw in (text or "").splitlines():
        raw = raw.strip()
        if not raw:
            continue
        match = _LRC_LINE_RE.match(raw)
        if not match:
            continue
        tags, lyric = match.group(1), match.group(2).strip()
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


def _search_lrclib(fetch, query: str, duration_ms: int) -> tuple[str | None, str | None]:
    url = "https://lrclib.net/api/search?" + urlencode({"q": query})
    try:
        results = fetch(url)
    except Exception:
        return None, None
    if not isinstance(results, list):
        return None, None
    chosen = _pick_search_result(results, duration_ms)
    if chosen is not None:
        lrc = chosen.get("syncedLyrics")
        if isinstance(lrc, str) and lrc:
            return lrc, None
    plain_choice = _pick_search_result(results, duration_ms, "plainLyrics")
    if plain_choice is not None:
        plain = plain_choice.get("plainLyrics")
        if isinstance(plain, str) and plain.strip():
            return None, plain
    return None, None


def _search_synced(fetch, query: str, duration_ms: int) -> str | None:
    synced, _ = _search_lrclib(fetch, query, duration_ms)
    return synced


def _plain_lyric_lines(text: str) -> list[str]:
    lines: list[str] = []
    for raw in (text or "").splitlines():
        line = raw.strip()
        if not line:
            continue
        match = _LRC_LINE_RE.match(line)
        if match:
            line = match.group(2).strip()
            if not line:
                continue
        elif _LRC_META_RE.match(line):
            continue
        lines.append(line)
    return lines


def _lyric_candidates(title: str, artist: str) -> list[tuple[str, str]]:
    """(title, artist) pairs to try: the upload's own, then "Artist - Title" splits."""
    clean_title = _clean_title(title) or (title or "").strip()
    clean_artist = _clean_artist(artist)
    pairs = [(clean_title, clean_artist)]
    if " - " in clean_title:
        left, right = (part.strip() for part in clean_title.split(" - ", 1))
        if left and right:
            pairs.append((right, left))
            inner = re.findall(r"\(([^)]+)\)", left)
            outer = re.sub(r"\s*\(.*?\)\s*", "", left).strip()
            pairs += [(right, name.strip()) for name in inner if name.strip()]
            if outer:
                pairs.append((right, outer))
            pairs.append((left, right))
    seen, out = set(), []
    for pair in pairs:
        if pair[0] and pair not in seen:
            seen.add(pair)
            out.append(pair)
    return out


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
        except Exception:
            continue
        if isinstance(reference, str) and reference.strip():
            return reference
    return ""

def _search_lyrics(query: str) -> str:
    """Search the live web for lyric pages and join their excerpts into one reference text. Never raises."""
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
        with urllib.request.urlopen(request, timeout=SEARCH_TIMEOUT_S) as response:
            found = json.loads(response.read().decode("utf-8"))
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
    except Exception:
        return ""


_LYRICS_HEADING_HASH_RE = re.compile(r"^#+\s*(?:가사|lyrics)\b", re.IGNORECASE)
_DURATION_META_RE = re.compile(r"\s-\s*\d{1,2}:\d{2}\s*$")
_RESULT_HEADER_RE = re.compile(r"\s-\s(?:지니|Genie|멜론|Melon|벅스|Bugs|FLO)(?:\s|$)", re.IGNORECASE)
_MZ_TAG_RE = re.compile(r"</?\s*MZ\s*>|\[/?\s*MZ\s*\]", re.IGNORECASE)


def _is_lyrics_heading(line: str) -> bool:
    text = line.strip()
    if not text:
        return False
    lowered = text.lower()
    if lowered in ("가사", "lyrics"):
        return True
    if _LYRICS_HEADING_HASH_RE.match(text):
        return True
    return text.endswith(" 가사")


def _is_lyrics_boilerplate(line: str) -> bool:
    text = line.strip()
    if not text:
        return True
    if text.startswith("```") or "http" in text:
        return True
    if _DURATION_META_RE.search(text):
        return True
    if "가사오류신고" in text or "프린트" in text or "[전체선택]" in text:
        return True
    if _MZ_TAG_RE.fullmatch(text) or text.upper() == "MZ":
        return True
    return False


def _next_non_empty_line(lines: list[str], start: int) -> str:
    for line in lines[start:]:
        stripped = line.strip()
        if stripped:
            return stripped
    return ""


def _lyrics_from_reference(reference: str) -> list[str]:
    """Deterministically pull lyric lines from a web-search reference excerpt block."""
    if not isinstance(reference, str) or not reference.strip():
        return []
    raw_lines = reference.splitlines()
    start = None
    for index, line in enumerate(raw_lines):
        if _is_lyrics_heading(line):
            start = index + 1
            break
    if start is None:
        return []
    collected: list[str] = []
    started = False
    for index in range(start, len(raw_lines)):
        text = raw_lines[index].strip()
        if not text:
            continue
        if _is_lyrics_heading(text):
            if started:
                break
            continue
        next_line = _next_non_empty_line(raw_lines, index + 1)
        if next_line.startswith("http"):
            if started:
                break
            continue
        if started and _RESULT_HEADER_RE.search(text):
            break
        if _is_lyrics_boilerplate(text) or text.startswith("#"):
            continue
        cleaned = _MZ_TAG_RE.sub("", text).strip()
        if not cleaned:
            continue
        started = True
        collected.append(cleaned)
    if len(collected) < 4:
        return []
    return collected


def _mend_lyrics(title: str, artist: str, lines: list[str], reference: str) -> list[str]:
    """Ask the fast model to fix lyric lines against web excerpts. Never raises."""
    try:
        import model_choice

        song = f"{title} - {artist}".strip(" -")
        if lines:
            instruction = (
                "Fix typos, misheard words, wrong words and stray other-language or wrong-song text in these "
                f"lyrics for {song}. Use ONLY the web search excerpts as evidence. Keep the exact line count and "
                "line order; timestamps are stored separately. Return JSON {\"lines\": [...]} with one corrected "
                "string per input line."
            )
            numbered = "\n".join(f"{index + 1}. {line}" for index, line in enumerate(lines))
            user = f"{instruction}\n\nInput lines:\n{numbered}\n\nWeb search excerpts:\n{reference}"
        else:
            instruction = (
                f"Extract the full lyrics of the song {song} in order from the web search excerpts below. "
                "Use ONLY the excerpts as evidence. Return JSON {\"lines\": [...]} with one lyric line per string."
            )
            user = f"{instruction}\n\nWeb search excerpts:\n{reference}"
        if lines:
            max_tokens = max(600, min(4000, len(lines) * 80 + 400))
            timeout = 8
        else:
            max_tokens = max(2400, min(4000, len(lines) * 80 + 400))
            timeout = 15
        result = model_choice.ask(
            "datamaker/bunker-flash",
            [
                {
                    "role": "system",
                    "content": (
                        "You correct song lyrics against web evidence. "
                        "Respond with exactly one JSON object {\"lines\": [...]} and nothing else."
                    ),
                },
                {"role": "user", "content": user},
            ],
            max_tokens,
            "low",
            timeout=timeout,
        )
        if not isinstance(result, str) or not result.strip():
            return list(lines)
        payload = json.loads(result)
        if not isinstance(payload, dict) or not isinstance(payload.get("lines"), list):
            return list(lines)
        fixed = [item.strip() for item in payload["lines"] if isinstance(item, str)]
        if len(fixed) != len(payload["lines"]):
            return list(lines)
        if lines and (not fixed or len(fixed) != len(lines)):
            return list(lines)
        return fixed if fixed and all(fixed) else list(lines)
    except Exception:
        return list(lines)


def _corrected_lines(title: str, artist: str, lines: list[str], reference: str, correct) -> list[str] | None:
    try:
        corrected = correct(title, artist, list(lines), reference)
    except Exception:
        return None
    if not isinstance(corrected, list) or not corrected or len(corrected) != len(lines):
        return None
    if not all(isinstance(text, str) for text in corrected):
        return None
    return [text.strip() for text in corrected]


def _extract_from_reference(reference: str, title: str, artist: str, correct) -> list[str] | None:
    try:
        extracted = correct(title, artist, [], reference)
    except Exception:
        return None
    if not isinstance(extracted, list):
        return None
    texts = [text.strip() for text in extracted if isinstance(text, str) and text.strip()]
    return texts or None


def _mend_synced(lines: list[dict], title: str, artist: str, search, correct) -> list[dict]:
    clean_title, clean_artist = _web_lyric_identity(title, artist)
    reference = _search_reference(clean_title, clean_artist, search)
    if not reference:
        return lines
    corrected = _corrected_lines(clean_title, clean_artist, [line["text"] for line in lines], reference, correct)
    if corrected is None:
        return lines
    if all("t_ms" in line for line in lines):
        return [{"t_ms": line["t_ms"], "text": text} for line, text in zip(lines, corrected)]
    return [{"text": text} for text in corrected]


def _extract_lyrics(title: str, artist: str, search, correct) -> list[dict] | None:
    clean_title, clean_artist = _web_lyric_identity(title, artist)
    reference = _search_reference(clean_title, clean_artist, search)
    if not reference:
        return None
    direct = _lyrics_from_reference(reference)
    if len(direct) >= 4:
        return [{"text": line} for line in direct]
    texts = _extract_from_reference(reference, clean_title, clean_artist, correct)
    if not texts:
        return None
    return [{"text": text} for text in texts]


def _plain_lyrics_with_web(lines: list[str], title: str, artist: str, search, correct) -> list[dict]:
    clean_title, clean_artist = _web_lyric_identity(title, artist)
    reference = _search_reference(clean_title, clean_artist, search)
    if reference:
        texts = _extract_from_reference(reference, clean_title, clean_artist, correct)
        if texts:
            return [{"text": text} for text in texts]
        corrected = _corrected_lines(clean_title, clean_artist, lines, reference, correct)
        if corrected:
            return [{"text": text} for text in corrected]
    return [{"text": line} for line in lines]


def lyrics(title: str, artist: str, duration_ms: int, fetch=None, *, search=None, correct=None) -> list[dict] | None:
    production = fetch is None
    if fetch is None:
        fetch = _lyrics_fetch
    use_web = production or search is not None
    if use_web:
        if search is None:
            search = _search_lyrics
        if correct is None:
            correct = _mend_lyrics
    candidates = _lyric_candidates(title, artist)
    if not candidates:
        return None
    synced = None
    plain = None
    for clean_title, clean_artist in candidates:
        try:
            data = fetch(_lrclib_get_url(clean_title, clean_artist, duration_ms))
        except Exception:
            data = None
        if isinstance(data, dict):
            if data.get("syncedLyrics"):
                synced = data["syncedLyrics"]
                break
            candidate_plain = data.get("plainLyrics")
            if plain is None and isinstance(candidate_plain, str) and candidate_plain.strip():
                plain = candidate_plain
    if not synced:
        for clean_title, clean_artist in candidates:
            found_synced, found_plain = _search_lrclib(fetch, f"{clean_title} {clean_artist}".strip(), duration_ms)
            if found_synced:
                synced = found_synced
                break
            if plain is None and found_plain:
                plain = found_plain
    lines: list[dict] = []
    if isinstance(synced, str):
        lines = parse_lrc(synced)
    if lines:
        if use_web:
            return _mend_synced(lines, title, artist, search, correct)
        return lines
    if use_web:
        plain_lines = _plain_lyric_lines(plain) if plain else []
        if plain_lines:
            return _plain_lyrics_with_web(plain_lines, title, artist, search, correct)
        return _extract_lyrics(title, artist, search, correct)
    return None
