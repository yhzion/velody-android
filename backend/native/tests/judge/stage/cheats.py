#!/usr/bin/python3 -IB
"""Wrong copies of the Python stage server, one small change each, for accept.py (the HTTP side of the stage).

  python3 -IB cheats.py --serve NAME    private child of accept.py only
  python3 cheats.py --list              every copy with the rows that must catch it
  python3 judge_cheats.py --check 6     every copy through its rows: each must FAIL; honest ones must pass

A copy is today's director (backend/stage/director.py of STAGE_REPO) with one function bent before main() runs, behind the
doors the judge opens for every run (the page's folder, the tile source, a cover, a cast under way, a page beside the app,
a picture being made, the mount table). The honest variants change only what plan.md leaves free: today, close, chunked,
writes, http10, noserver, longhead, short-wait, delay, dateless.
"""

from __future__ import annotations

import asyncio
import functools
import gzip
import hashlib
import hmac
import json
import logging
import os
import re
import socket
import sys
import time
from concurrent.futures import Future
from http.cookies import SimpleCookie
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qs, unquote, urlencode, urlsplit

HERE = Path(__file__).resolve().parent
REPO = Path(os.environ.get("STAGE_REPO") or HERE.parents[4]).resolve()
BACKEND = REPO / "backend"
VARIANTS: dict[str, tuple[str, bool, object]] = {}  # name -> (rows, honest, bend)
GZ_TYPES = (".js", ".mjs", ".css", ".html", ".json", ".svg")


def cheat(name: str, rows: str, honest=False):
    def put(bend):
        VARIANTS[name] = (rows, honest, bend)
        return bend

    return put


def modules():
    sys.path[:0] = [str(BACKEND / "stage"), str(BACKEND)]
    # Use the checkout's normal source-id lookup. Never substitute a stale extension from another build.
    import mimetypes  # noqa: E402
    import access, asset_mount, basemap, cast, common, director, finder, paper, painter, podcast_media, tile_index  # noqa: E402
    from websockets.http11 import Response
    from websockets.server import OPEN, ServerProtocol

    return SimpleNamespace(
        mimetypes=mimetypes,
        access=access,
        asset_mount=asset_mount,
        basemap=basemap,
        cast=cast,
        common=common,
        director=director,
        finder=finder,
        paper=paper,
        painter=painter,
        podcast_media=podcast_media,
        tile_index=tile_index,
        Response=Response,
        ServerProtocol=ServerProtocol,
        OPEN=OPEN,
    )


# --- the doors every run opens (what plan.md asks the Rust program for) -----------------------


def doors(m):
    d = m.director
    # Test the HTTP upgrade decision only. Never start a real device, cast or control session after a 101.
    original_serve = d.serve

    async def handshake_only(connection):
        await connection.wait_closed()

    def serve(handler, *args, **kwargs):
        return original_serve(handshake_only, *args, **kwargs)

    d.serve = serve
    if web := os.environ.get("VELODY_STAGE_WEB"):
        d.WEB = Path(web)
    if source := os.environ.get("VELODY_OFM_SOURCE"):
        m.basemap.SOURCE = source
    cover = os.environ.get("VELODY_TEST_COVER")

    def coming_sleeve(track):
        # Even the no-hooks run must not ask a real cover service.
        job = Future()
        job.set_result(Path(cover) if cover and track == {"title": "T" * 200, "artist": "A"} else None)
        return job

    d.song_concept.coming_sleeve = coming_sleeve
    if apps := os.environ.get("VELODY_TEST_APPS"):
        d.session(apps).apps = 1
    if os.environ.get("VELODY_TEST_CASTING"):
        one = m.cast.Cast(None)
        one.app, one.receivers = object(), [object()]
        m.cast.CASTS["judge"] = one
    if names := os.environ.get("VELODY_TEST_PAINTING"):
        for name in filter(None, names.split(",")):
            m.painter.painting[name] = Future()  # never done
    if info := os.environ.get("VELODY_TEST_MOUNTINFO"):
        real = open
        m.asset_mount.open = lambda file, *a, **k: real(info, *a, **k) if file == "/proc/self/mountinfo" else real(file, *a, **k)


# --- tools for the bends ------------------------------------------------------------------------


def wrap(m, before=None, after=None):
    """process_request with ``before`` (a 1-tuple answer short-circuits; a coroutine is awaited) and ``after``."""
    orig = m.director.process_request

    async def process_request(connection, request):
        if before is not None:
            first = before(connection, request)
            if asyncio.iscoroutine(first):
                first = await first
            if first is not None:
                return first[0]
        answer = await orig(connection, request)
        return after(connection, request, answer) if after else answer

    m.director.process_request = process_request


def items(r):
    return [(n, v) for n, v in r.headers.raw_items()]


def suffix(path):
    return Path(urlsplit(path).path).suffix


def as_304(r):
    return m_response(304, "Not Modified", [(n, v) for n, v in items(r) if n.lower() not in ("content-length", "content-encoding", "vary")], b"")


def m_response(status, reason, headers, body):
    from websockets.datastructures import Headers
    from websockets.http11 import Response

    return Response(status, reason, Headers(headers), body)


def found(m, request):
    answer = m.director.locate(urlsplit(request.path).path)
    return answer[0] if answer else None


def as_206(headers, body, a, b, total=None):
    head = [(n, v) for n, v in headers if n.lower() != "content-length"]
    head += [("Content-Range", f"bytes {a}-{b}/{len(body) if total is None else total}"), ("Content-Length", str(max(0, b - a + 1)))]
    return m_response(206, "Partial Content", head, body[a : b + 1])


def welcome_like(m, **f):
    """welcome() with one check bent; ``f`` says which."""
    d, a = m.director, m.access
    trusted = (lambda address: address in d.LOOPBACK or a.trusted(address)) if f.get("loopback_trusted") else a.trusted
    has_pass = d.has_pass
    if f.get("pass_any"):
        has_pass = lambda request: SimpleCookie(request.headers.get("Cookie", "")).get("velody-named") is not None
    token_of = d.token_of

    def welcome(connection, request):
        host, origin, path = request.headers.get("Host", ""), request.headers.get("Origin"), urlsplit(request.path).path
        hostname = urlsplit(f"//{host}").hostname
        here = connection.remote_address[0] in d.LOOPBACK and (f.get("any_host") or hostname in (*d.LOOPBACK, "localhost"))
        if path in ("/control", "/casting"):
            if path == "/control" and f.get("ws_token"):
                return bool(token_of(request))
            if f.get("any_host") or f.get("control_origin") or f.get("casting_origin"):
                return here and (origin is None or f.get("control_origin") and path == "/control" or f.get("casting_origin") and path == "/casting")
            if f.get("control_token") and path == "/control" and token_of(request):
                return True
            return here and origin is None
        if f.get("cover_free") and path == "/cover":
            return True
        named = trusted(connection.remote_address[0]) and (f.get("named_no_address") or d.by_address(host)) and (f.get("named_all") or path in ("/", "/ws", "/cast", "/eyes") or has_pass(request))
        if f.get("origin") == "skip" or f.get("any_host"):
            foreign = False
        elif f.get("origin") == "host":
            foreign = origin is not None and urlsplit(origin).hostname != hostname
        else:
            foreign = origin is not None and urlsplit(origin).netloc != host
        return not foreign and (here or named or bool(token_of(request)))

    d.welcome = welcome


def token_like(m, mode):
    d = m.director

    def token_of(request):
        cookie = SimpleCookie(request.headers.get("Cookie", "")).get("velody")
        query = parse_qs(urlsplit(request.path).query)
        given = query.get("token", [cookie.value if cookie else ""])[0]
        if mode == "cookie_first" and cookie:
            given = cookie.value
        if mode == "any_key":
            given = next((v for values in query.values() for v in values), "")
        if mode == "paper_free":
            place = found(m, request)
            if place is not None and m.paper.SHOWN.resolve() in place.parents:
                return "paper"
        try:
            right = d.TOKEN_FILE.read_text()
        except FileNotFoundError:
            return given if mode == "missing_ok" else ""
        if mode == "conflated":
            right = m.podcast_media.TOKEN_FILE.read_text()
        right = right if mode == "unstripped" else right.strip()
        if mode == "prefix":
            return right if right.startswith(given) else ""
        return right if hmac.compare_digest(given.encode(), right.encode()) else ""

    d.token_of = token_of


def locate_like(m, *, resolve=True, decode=False, guard="all", media=None, songs=None, fonts_files=True, index=True, tile_re=r"tile-[\w-]+\.webp", tile_match=False, tiles_fresh=False):
    """locate() with one step bent."""
    d = m.director

    def locate(path):
        if decode:
            path = unquote(path)
        if path == "/" and index:
            path = "/index.html"
        if d.NAS_TEXTURES and path.startswith("/media/tiles/"):
            name = path.removeprefix("/media/tiles/")
            hit = re.match(tile_re, name) if tile_match else re.fullmatch(tile_re, name)
            return (d.TILES / name, d.FRESH if tiles_fresh else d.LASTING) if hit else None
        for prefix, root, keep in (("/songs/", d.SONGS, songs or d.FRESH), ("/media/", d.DATA, media or d.LASTING), ("/fonts/", d.DATA / "fonts", d.FRESH), ("/", d.WEB, d.FRESH)):
            if path.startswith(prefix):
                f = (root / path[len(prefix) :]).resolve() if resolve else root / path[len(prefix) :]
                under = (d.DATA / "tiles").resolve() in f.parents
                if guard == "off":
                    under = False
                elif guard == "narrow":
                    under = under and f.name.startswith("tile-")
                if under and (d.NAS_TEXTURES or f.parent != d.TILES.resolve() or not f.name.startswith("tile-") or f.suffix != ".webp"):
                    return None
                keep = d.LASTING if fonts_files and path.startswith("/fonts/files/") else keep
                return (f, keep) if not resolve or root.resolve() in f.parents else None
        return None

    d.locate = locate


def authorized_file_like(m, *, no_expiry=False, fixed_path=False, max4=False, loose=False, key_unstripped=False, env_ignored=False):
    p = m.podcast_media

    def authorized_file(target):
        url = urlsplit(target)
        match = (re.match if loose else re.fullmatch)(rf"{p.PREFIX}(\w[\w-]*)\.m4a", url.path)
        if not match:
            return None
        try:
            query = parse_qs(url.query, max_num_fields=4 if max4 else 3)
            expires, nonce, signature = (query.get(name, []) for name in ("until", "play", "sig"))
            if not (len(expires) == len(nonce) == len(signature) == 1):
                return None
            expiry, play, tag = expires[0], nonce[0], signature[0]
            if not re.fullmatch(r"[0-9]{1,12}", expiry) or not re.fullmatch(r"[0-9a-f]{32}", play) or not re.fullmatch(r"[0-9a-f]{64}", tag):
                return None
            key_file = Path.home() / ".config/velody/gateway.token" if env_ignored else p.TOKEN_FILE
            key = key_file.read_bytes()
            key = key if key_unstripped else key.strip()
            path = f"{p.PREFIX}velody-pod-{'0' * 32}.m4a" if fixed_path else url.path
            if (not no_expiry and int(expiry) <= time.time()) or not hmac.compare_digest(tag, p._sign(key, path, expiry, play)):
                return None
        except OSError, ValueError:
            return None
        return p.episode_file(match[1])

    p.authorized_file = authorized_file


def get_like(m, *, decode=True, full=True, cache=False, png_gzip=False, fresh_swap=False, pbf_json=False, length_plain=False):
    """basemap.get with one step bent."""
    b = m.basemap
    kept = {}

    def get(path, squeeze):
        path = unquote(path) if decode else path
        if not (b.PATHS.fullmatch(path) if full else b.PATHS.match(path)):
            raise LookupError(path)
        body = kept[path, squeeze] if cache and (path, squeeze) in kept else m.finder.fetch(b.SOURCE + path, 8)
        kind = "application/json" if pbf_json and path.endswith(".pbf") else b.TYPES.get(path.rpartition(".")[2], "application/json")
        lasting = True if fresh_swap else (path == "planet" or path.startswith("styles/"))  # fresh_swap: what names the edition is kept a week
        headers = [("Content-Type", kind), ("Cache-Control", b.LASTING if lasting else b.FRESH)]
        plain = len(body)
        if squeeze and (kind != "image/png" or png_gzip):
            body = gzip.compress(body, 5)
            headers += [("Content-Encoding", "gzip"), ("Vary", "Accept-Encoding")]
        if cache:
            kept[path, squeeze] = body
        return body, [*headers, ("Content-Length", str(plain if length_plain and squeeze else len(body)))]

    b.get = get


# --- the gate (rows R02, R03, R04, R05) -----------------------------------------------------------


@cheat("origin-skipped", "R02 R03")
def _(m):
    welcome_like(m, origin="skip")


@cheat("origin-host-only", "R02")
def _(m):
    welcome_like(m, origin="host")


@cheat("host-any", "R02 R03")
def _(m):
    welcome_like(m, any_host=True)


@cheat("control-token", "R02")
def _(m):
    welcome_like(m, control_token=True)


@cheat("control-origin", "R02")
def _(m):
    welcome_like(m, control_origin=True)


@cheat("casting-origin", "R02")
def _(m):
    welcome_like(m, casting_origin=True)


@cheat("ws-needs-token", "R02 R05")
def _(m):
    welcome_like(m, ws_token=True)


@cheat("cover-needs-no-gate", "R02 R16")
def _(m):
    welcome_like(m, cover_free=True)


@cheat("named-needs-no-address", "R03")
def _(m):
    welcome_like(m, named_no_address=True)


@cheat("named-opens-everything", "R03")
def _(m):
    welcome_like(m, named_all=True)


@cheat("pass-not-compared", "R03")
def _(m):
    welcome_like(m, pass_any=True)


@cheat("loopback-trusted", "R15")
def _(m):
    welcome_like(m, loopback_trusted=True)


@cheat("token-prefix", "R02")
def _(m):
    token_like(m, "prefix")


@cheat("token-any-key", "R02")
def _(m):
    token_like(m, "any_key")


@cheat("cookie-over-query", "R02")
def _(m):
    token_like(m, "cookie_first")


@cheat("token-unstripped", "R02 R15")
def _(m):
    token_like(m, "unstripped")


@cheat("token-files-conflated", "R02 R15")
def _(m):
    token_like(m, "conflated")


@cheat("token-file-missing-passes", "R15")
def _(m):
    token_like(m, "missing_ok")


@cheat("paper-needs-no-token", "R13")
def _(m):
    token_like(m, "paper_free")


@cheat("named-pass-other", "R03")
def _(m):
    m.director.named_pass = lambda: hmac.new(m.director.TOKEN_FILE.read_bytes().strip(), b"the phone she has named", "sha256").hexdigest()


@cheat("cookie-flags", "R03")
def _(m):
    def after(_, __, r):
        if r is not None and r.headers.get("Set-Cookie"):
            r.headers["Set-Cookie"] = r.headers["Set-Cookie"].replace("HttpOnly; ", "").replace("Strict", "Lax")
        return r

    wrap(m, after=after)


@cheat("cookie-on-every-file", "R01 R03")
def _(m):
    def after(_, request, r):
        if r is not None and r.status_code in (200, 206, 304) and "Set-Cookie" not in r.headers and urlsplit(request.path).path != "/":
            r.headers["Set-Cookie"] = f"velody-named={m.director.named_pass()}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000"
        return r

    wrap(m, after=after)


@cheat("cookie-not-when-empty", "R15")
def _(m):
    def after(_, __, r):
        if r is not None and r.headers.get("Set-Cookie", "").startswith("velody-named=;"):
            del r.headers["Set-Cookie"]
        return r

    wrap(m, after=after)


def beside_like(m, *, app_blank=False, query_lost=False):
    def beside_the_phone(request):
        asked = {k: v[0] for k, v in parse_qs(urlsplit(request.path).query, keep_blank_values=app_blank).items()}
        s = m.director.SESSIONS.get(asked.pop("device", ""))
        if not s or not s.apps or "app" in asked:
            return None
        return f"/?{urlencode({'watch': s.device} if query_lost else {**asked, 'watch': s.device})}"

    m.director.beside_the_phone = beside_the_phone


@cheat("redirect-app-blank", "R04")
def _(m):
    beside_like(m, app_blank=True)


@cheat("redirect-query-lost", "R04")
def _(m):
    beside_like(m, query_lost=True)


@cheat("redirect-no-store", "R04")
def _(m):
    wrap(m, after=lambda _, __, r: ([r.headers.__delitem__("Cache-Control")], r)[1] if r is not None and r.status_code == 302 else r)


@cheat("redirect-no-length", "R04")
def _(m):
    wrap(m, after=lambda _, __, r: ([r.headers.__delitem__("Content-Length")], r)[1] if r is not None and r.status_code == 302 else r)


@cheat("gate-after-redirect", "R04")
def _(m):
    def before(connection, request):
        if urlsplit(request.path).path == "/" and (there := m.director.beside_the_phone(request)):
            return (m_response(302, "Found", [("Location", there), ("Cache-Control", "no-store"), ("Content-Length", "0")], b""),)

    wrap(m, before=before)


@cheat("casting-before-gate", "R02")
def _(m):
    def before(connection, request):
        if urlsplit(request.path).path == "/casting":
            return (connection.respond(200, json.dumps({"casting": m.cast.under_way()}) + "\n"),)

    wrap(m, before=before)


@cheat("ws-ungated", "R02 R05")
def _(m):
    wrap(m, before=lambda _, request: (None,) if urlsplit(request.path).path in ("/ws", "/control") else None)


@cheat("cast-ungated", "R02 R03")
def _(m):
    wrap(m, before=lambda _, request: (None,) if urlsplit(request.path).path in ("/cast", "/eyes") else None)


@cheat("control-is-a-page", "R02 R05")
def _(m):
    wrap(m, before=lambda c, request: (c.respond(403, "forbidden\n"),) if urlsplit(request.path).path == "/control" else None)


@cheat("upgrade-blocks-files", "R05")
def _(m):
    wrap(m, before=lambda c, request: (c.respond(403, "forbidden\n"),) if "Upgrade" in request.headers and not urlsplit(request.path).path.startswith("/podcasts/") else None)


# --- files (rows R01, R06, R07, R08, R09) ---------------------------------------------------------


@cheat("escape-by-join", "R06")
def _(m):
    locate_like(m, resolve=False)


@cheat("escape-percent-decoded", "R06")
def _(m):
    locate_like(m, decode=True)


@cheat("tiles-guard-off", "R13")
def _(m):
    locate_like(m, guard="off")


@cheat("tiles-guard-narrow", "R13")
def _(m):
    locate_like(m, guard="narrow")


@cheat("cache-media-fresh", "R06")
def _(m):
    locate_like(m, media="no-cache")


@cheat("cache-songs-lasting", "R06")
def _(m):
    locate_like(m, songs="public, max-age=31536000, immutable")


@cheat("cache-fonts-files-fresh", "R06")
def _(m):
    locate_like(m, fonts_files=False)


@cheat("index-not-served", "R01")
def _(m):
    locate_like(m, index=False)


@cheat("tile-name-loose", "R12")
def _(m):
    locate_like(m, tile_match=True)


@cheat("nas-tiles-fresh", "R12")
def _(m):
    locate_like(m, tiles_fresh=True)


@cheat("type-mjs-octet", "R01")
def _(m):
    m.mimetypes.add_type("application/octet-stream", ".mjs")


@cheat("type-webp-png", "R01 R06")
def _(m):
    m.mimetypes.add_type("image/png", ".webp")


@cheat("type-ts-octet", "R01")
def _(m):
    m.mimetypes.add_type("application/octet-stream", ".ts")


@cheat("type-m3u8-octet", "R01 R09")
def _(m):
    m.mimetypes.add_type("application/octet-stream", ".m3u8")


@cheat("html-no-csp", "R01")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (
            (r.headers.__delitem__("Content-Security-Policy"), r)[1]
            if r is not None and suffix(request.path) == ".html" and "Content-Security-Policy" in r.headers and not r.headers["Content-Security-Policy"].startswith("sandbox")
            else r
        ),
    )


@cheat("csp-no-hash", "R01")
def _(m):
    @functools.lru_cache(4)
    def policy(page, changed):
        return (
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
            "media-src 'self'; font-src 'self'; connect-src 'self' data: blob:; worker-src 'self' blob:; frame-src 'self' https://www.youtube.com; "
            "base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        )

    m.director.policy = policy


@cheat("policy-stale", "R01")
def _(m):
    original = m.director.policy
    inner = functools.lru_cache(4)(lambda page: original(page, 0))
    m.director.policy = lambda page, changed: inner(page)


@cheat("gzip-cache-stale", "R01 R08")
def _(m):
    original = m.director.squeezed
    inner = functools.lru_cache(64)(lambda f: original(f, 0))
    m.director.squeezed = lambda f, changed: inner(f)


@cheat("csp-on-every-file", "R01 R06")
def _(m):
    def after(_, request, r):
        f = found(m, request)
        if r is not None and r.status_code in (200, 206) and f is not None and f.is_file() and "Content-Security-Policy" not in r.headers:
            r.headers["Content-Security-Policy"] = m.director.policy(f, f.stat().st_mtime_ns)
        return r

    wrap(m, after=after)


@cheat("accept-ranges-none", "R01 R07")
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__delitem__("Accept-Ranges"), r)[1] if r is not None and "Accept-Ranges" in r.headers else r)


@cheat("no-vary", "R08")
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__delitem__("Vary"), r)[1] if r is not None and "Vary" in r.headers else r)


@cheat("content-length-plus-one", "R01")
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__setitem__("Content-Length", str(int(r.headers["Content-Length"]) + 1)), r)[1] if r is not None and r.status_code in (200, 206) else r)


@cheat("unknown-404", "R06")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: m_response(404, "Not Found", items(r), b"not found\n") if r is not None and r.status_code == 403 and m.director.locate(urlsplit(request.path).path) is None else r,
    )


@cheat("missing-403", "R06 R13")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (
            m_response(403, "Forbidden", items(r), b"forbidden\n") if r is not None and r.status_code == 404 and not urlsplit(request.path).path.startswith("/media/tiles/") else r
        ),
    )


@cheat("folder-served", "R13")
def _(m):
    wrap(
        m,
        before=lambda c, request: (c.respond(500, "Failed to open a WebSocket connection.\nSee server log for more information.\n"),) if (f := found(m, request)) is not None and f.is_dir() else None,
    )


@cheat("etag-decimal", "R07")
def _(m):
    def after(_, request, r):
        f = found(m, request)
        if r is not None and "ETag" in r.headers and f is not None and f.is_file():
            info = f.stat()
            r.headers["ETag"] = f'"{info.st_mtime_ns}-{info.st_size}"'
        return r

    wrap(m, after=after)


def etag_like(m, kind):
    def after(_, request, r):
        if r is None or r.status_code != 200 or "ETag" not in r.headers:
            return r
        asked, tag = request.headers.get("If-None-Match", ""), r.headers["ETag"]
        if kind == "star" and asked == "*" or kind == "weak" and asked == f"W/{tag}" or kind == "list" and tag in asked.split(","):
            return as_304(r)
        return r

    wrap(m, after=after)


@cheat("etag-star-304", "R07")
def _(m):
    etag_like(m, "star")


@cheat("etag-weak-304", "R07")
def _(m):
    etag_like(m, "weak")


@cheat("etag-list-304", "R07")
def _(m):
    etag_like(m, "list")


@cheat("m3u8-304", "R07 R09")
def _(m):
    wrap(
        m, after=lambda _, request, r: as_304(r) if r is not None and r.status_code == 200 and suffix(request.path) == ".m3u8" and request.headers.get("If-None-Match") == r.headers.get("ETag") else r
    )


@cheat("304-with-length", "R07")
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__setitem__("Content-Length", "0"), r)[1] if r is not None and r.status_code == 304 else r)


@cheat("304-base-headers-only", "R07")
def _(m):
    wrap(
        m,
        after=lambda _, __, r: (
            ([r.headers.__delitem__(n) for n in ("Set-Cookie", "Content-Security-Policy", "Referrer-Policy") if n in r.headers], r)[1] if r is not None and r.status_code == 304 else r
        ),
    )


@cheat("gzip-before-304", "R07")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (
            (r.headers.__setitem__("Content-Encoding", "gzip"), r.headers.__setitem__("Vary", "Accept-Encoding"), r)[2]
            if r is not None and r.status_code == 304 and suffix(request.path) in GZ_TYPES and "gzip" in request.headers.get("Accept-Encoding", "")
            else r
        ),
    )


@cheat("gzip-tokens", "R08")
def _(m):
    def after(_, request, r):
        if r is not None and r.headers.get("Content-Encoding") == "gzip" and "gzip" not in [t.strip().split(";")[0] for t in request.headers.get("Accept-Encoding", "").split(",")]:
            r.body = gzip.decompress(r.body)
            del r.headers["Content-Encoding"]
            del r.headers["Vary"]
            r.headers["Content-Length"] = str(len(r.body))
        return r

    wrap(m, after=after)


@cheat("gzip-webp", "R08")
def _(m):
    def after(_, request, r):
        if r is not None and r.status_code == 200 and suffix(request.path) == ".webp" and "gzip" in request.headers.get("Accept-Encoding", ""):
            r.body = gzip.compress(r.body, 6)
            r.headers["Content-Encoding"], r.headers["Vary"] = "gzip", "Accept-Encoding"
            r.headers["Content-Length"] = str(len(r.body))
        return r

    wrap(m, after=after)


@cheat("gzip-mtime", "R08")
def _(m):
    m.director.squeezed = functools.lru_cache(64)(lambda f, changed: gzip.compress(f.read_bytes(), 6, mtime=1_700_000_000))


@cheat("range-plain-slice", "R08")
def _(m):
    def after(_, request, r):
        f = found(m, request)
        if r is not None and r.status_code == 206 and r.headers.get("Content-Encoding") == "gzip" and f is not None:
            a, b = (int(x) for x in r.headers["Content-Range"].split(" ")[1].split("/")[0].split("-"))
            return as_206([(n, v) for n, v in items(r) if n.lower() not in ("content-encoding", "vary")], f.read_bytes(), a, b)
        return r

    wrap(m, after=after)


RANGE = re.compile(r"bytes=(\d{1,15})-(\d{0,15})")


def file_head(m, request, f, keep):
    import mimetypes

    info = f.stat()
    head = [("Content-Type", mimetypes.guess_type(f.name)[0] or "application/octet-stream"), ("Cache-Control", keep), ("ETag", f'"{info.st_mtime_ns:x}-{info.st_size:x}"'), ("Accept-Ranges", "bytes")]
    if f.suffix == ".html":
        head.append(("Content-Security-Policy", m.director.policy(f, info.st_mtime_ns)))
    return head


def range_before(m, kind):
    def before(connection, request):
        header = request.headers.get("Range", "")
        hit = RANGE.fullmatch(header)
        f = found(m, request)
        if hit is None and kind != "sixteen" or f is None or not f.is_file() or f.suffix in GZ_TYPES:
            return None
        size, keep = f.stat().st_size, m.director.locate(urlsplit(request.path).path)[1]
        if kind == "sixteen" and re.fullmatch(r"bytes=\d{16}-\d*", header):
            request.headers["Range"] = f"bytes={int(header[6:].split('-')[0])}-{header.split('-')[1]}"
        elif kind == "suffix" and re.fullmatch(r"bytes=-\d+", header):
            request.headers["Range"] = f"bytes={max(0, size - int(header[7:]))}-{size - 1}"
        elif kind == "multi" and hit is None and "," in header and RANGE.fullmatch(header.split(",")[0]):
            request.headers["Range"] = header.split(",")[0]
        elif kind == "swap" and hit and int(hit[1]) > int(hit[2]) and hit[2]:
            request.headers["Range"] = f"bytes={hit[2]}-{hit[1]}"
        elif kind == "416" and hit and int(hit[1]) <= int(hit[2] or size) and int(hit[1]) >= size:
            return (connection.respond(416, "range not satisfiable\n"),)
        elif kind == "past" and hit and not hit[2] and int(hit[1]) == size:
            head = file_head(m, request, f, keep) + [("Content-Range", f"bytes {size}-{size}/{size}"), ("Content-Length", "1")]
            return (m_response(206, "Partial Content", head, b""),)
        return None

    return before


def m3u8_like(m, kind):
    """The list's lines, rewritten another way."""

    def after(_, request, r):
        f = found(m, request)
        if r is None or f is None or suffix(request.path) != ".m3u8" or r.status_code not in (200, 206):
            return r
        token = m.director.token_of(request)
        if not token and kind != "no_token":
            return r
        head = [(n, v) for n, v in items(r) if n.lower() != "content-length"]
        if kind == "after_range":
            if r.status_code != 206:
                return r
            body = re.sub(rb"(?m)^([^#\s]+)$", rb"\1?token=" + token.encode(), r.body)
            return m_response(206, "Partial Content", head + [("Content-Length", str(len(body)))], body)
        line = (rb"\1&token=" if kind == "amp" else rb"\1?token=") + token.encode()
        body = re.sub(rb"(?m)^(.+)$" if kind == "comments" else rb"(?m)^([^#\s]+)$", line, f.read_bytes())
        if r.status_code == 206:
            first, last = (int(x) for x in r.headers["Content-Range"].split(" ")[1].split("/")[0].split("-"))
            body = body[first : last + 1]
        return m_response(r.status_code, r.reason_phrase, head + [("Content-Length", str(len(body)))], body)

    wrap(m, after=after)


@cheat("m3u8-amp-token", "R09")
def _(m):
    m3u8_like(m, "amp")


@cheat("m3u8-comments-too", "R09")
def _(m):
    m3u8_like(m, "comments")


@cheat("m3u8-no-token-too", "R09")
def _(m):
    m3u8_like(m, "no_token")


@cheat("m3u8-range-before-rewrite", "R09")
def _(m):
    m3u8_like(m, "after_range")


# --- podcasts (row R10) -----------------------------------------------------------------------------


@cheat("podcast-welcome", "R10")
def _(m):
    wrap(m, before=lambda c, request: (c.respond(403, "forbidden\n"),) if urlsplit(request.path).path.startswith(m.podcast_media.PREFIX) and not m.director.welcome(c, request) else None)


@cheat("podcast-upgrade-ok", "R05 R10")
def _(m):
    wrap(m, before=lambda _, request: (request.headers.__delitem__("Upgrade"), None)[1] if "Upgrade" in request.headers and urlsplit(request.path).path.startswith(m.podcast_media.PREFIX) else None)


@cheat("podcast-symlink-ok", "R10")
def _(m):
    orig = m.podcast_media.authorized_file
    m.podcast_media.authorized_file = lambda target: (lambda f: (f.parent / (f.name + ".real")) if f is not None and f.is_symlink() else f)(orig(target))


@cheat("podcast-store", "R10")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (
            (r.headers.__setitem__("Cache-Control", "private, max-age=3600"), r)[1]
            if r is not None and urlsplit(request.path).path.startswith(m.podcast_media.PREFIX) and r.status_code in (200, 206)
            else r
        ),
    )


@cheat("podcast-no-referrer", "R10")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (
            (r.headers.__delitem__("Referrer-Policy"), r)[1] if r is not None and urlsplit(request.path).path.startswith(m.podcast_media.PREFIX) and "Referrer-Policy" in r.headers else r
        ),
    )


@cheat("podcast-missing-403", "R10")
def _(m):
    wrap(m, before=lambda c, request: (c.respond(403, "forbidden\n"),) if (f := m.podcast_media.authorized_file(request.path)) is not None and not f.is_file() else None)


@cheat("podcast-no-expiry", "R10")
def _(m):
    authorized_file_like(m, no_expiry=True)


@cheat("podcast-sig-other-path", "R10")
def _(m):
    authorized_file_like(m, fixed_path=True)


@cheat("podcast-four-fields", "R10")
def _(m):
    authorized_file_like(m, max4=True)


@cheat("podcast-loose-shape", "R10")
def _(m):
    authorized_file_like(m, loose=True)


@cheat("podcast-key-unstripped", "R10")
def _(m):
    authorized_file_like(m, key_unstripped=True)


@cheat("podcast-key-file-ignored", "R10 R15")
def _(m):
    authorized_file_like(m, env_ignored=True)


# --- the map (row R11) -------------------------------------------------------------------------------


@cheat("ofm-no-decode", "R11")
def _(m):
    get_like(m, decode=False)


@cheat("ofm-prefix-match", "R11")
def _(m):
    get_like(m, full=False)


@cheat("ofm-cached", "R11")
def _(m):
    get_like(m, cache=True)


@cheat("ofm-gzip-png", "R11")
def _(m):
    get_like(m, png_gzip=True)


@cheat("ofm-planet-lasting", "R11")
def _(m):
    get_like(m, fresh_swap=True)


@cheat("ofm-pbf-json", "R11")
def _(m):
    get_like(m, pbf_json=True)


@cheat("ofm-length-plain", "R11")
def _(m):
    get_like(m, length_plain=True)


@cheat("ofm-404-on-upstream-failure", "R11")
def _(m):
    wrap(m, after=lambda _, request, r: m_response(404, "Not Found", items(r), b"not found\n") if r is not None and r.status_code == 502 and urlsplit(request.path).path.startswith("/ofm/") else r)


@cheat("ofm-502-on-unknown-path", "R11")
def _(m):
    wrap(m, after=lambda _, request, r: m_response(502, "Bad Gateway", items(r), b"not there\n") if r is not None and r.status_code == 404 and urlsplit(request.path).path.startswith("/ofm/") else r)


@cheat("ofm-etag-and-range", "R11")
def _(m):
    def after(_, request, r):
        if r is None or r.status_code != 200 or not urlsplit(request.path).path.startswith("/ofm/"):
            return r
        hit = RANGE.fullmatch(request.headers.get("Range", ""))
        if hit and int(hit[1]) <= int(hit[2] or len(r.body)) < len(r.body):
            return as_206(items(r) + [("ETag", f'"{hashlib.md5(r.body).hexdigest()}"'), ("Accept-Ranges", "bytes")], r.body, int(hit[1]), int(hit[2] or len(r.body)))
        r.headers["ETag"], r.headers["Accept-Ranges"] = f'"{hashlib.md5(r.body).hexdigest()}"', "bytes"
        return r

    wrap(m, after=after)


@cheat("ofm-gzip-tokens", "R11")
def _(m):
    async def before(connection, request):
        if not urlsplit(request.path).path.startswith("/ofm/"):
            return None
        tokens = [t.strip().split(";")[0] for t in request.headers.get("Accept-Encoding", "").split(",")]
        try:
            body, headers = await asyncio.to_thread(m.basemap.get, urlsplit(request.path).path.removeprefix("/ofm/"), "gzip" in tokens)
        except LookupError:
            return (connection.respond(404, "not found\n"),)
        except Exception:  # noqa: BLE001
            return (connection.respond(502, "not there\n"),)
        return (m_response(200, "OK", headers, body),)

    wrap(m, before=before)


# --- tiles from the mount (row R12) ----------------------------------------------------------------


@cheat("nas-local-shadow", "R12")
def _(m):
    orig = m.director.read_tile

    def read_tile(path):
        try:
            return orig(path)
        except OSError:
            f = m.director.LOCAL_TILES / path.name
            return f.stat(), f.read_bytes()

    m.director.read_tile = read_tile


@cheat("nas-job-no-wait", "R12")
def _(m):
    wrap(
        m,
        before=lambda c, request: (
            (c.respond(404, "not found\n"),)
            if (f := found(m, request)) is not None and m.director.NAS_TEXTURES and urlsplit(request.path).path.startswith("/media/tiles/") and not f.is_file()
            else None
        ),
    )


@cheat("nas-missing-404", "R12")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: m_response(404, "Not Found", items(r), b"not found\n") if r is not None and r.status_code == 503 and urlsplit(request.path).path.startswith("/media/tiles/") else r,
    )


def directory_like(m, *, verify=True, boundary=True, nofollow=True, under=True):
    """asset_mount.directory with one step bent."""
    a = m.asset_mount
    flags = a.DIRECTORY if nofollow else os.O_RDONLY | os.O_DIRECTORY

    def directory(path, mount, source):
        import contextlib

        @contextlib.contextmanager
        def body():
            if verify and under and (not path.is_absolute() or not mount.is_absolute() or not path.is_relative_to(mount)):
                raise OSError("asset directory must be under its NAS mount")
            root = os.open(mount, flags)
            current = root
            try:
                expected = a.mount_id(root)
                if verify and path.is_relative_to(mount):
                    with m.asset_mount.open("/proc/self/mountinfo") as info:
                        for row in info:
                            before, after = row.split(" - ", 1)
                            fields = before.split()
                            kind, remote, super_options = after.split(" ", 2)
                            if fields[0] == expected and fields[4] == str(mount) and kind == "cifs" and remote == source and "rw" in fields[5].split(",") and "rw" in super_options.strip().split(","):
                                break
                        else:
                            raise OSError("expected writable CIFS asset mount is unavailable")
                for part in path.relative_to(mount).parts if path.is_relative_to(mount) else path.parts:
                    try:
                        child = os.open(part, flags, dir_fd=current)
                    except FileNotFoundError as why:
                        raise OSError("NAS texture directory is unavailable") from why
                    if current != root:
                        os.close(current)
                    current = child
                    if boundary and a.mount_id(current) != expected:
                        raise OSError("asset directory crossed its mount boundary")
                yield current
            finally:
                if current != root:
                    os.close(current)
                os.close(root)

        @contextlib.contextmanager
        def opened():
            try:
                with body() as fd:
                    yield fd
            except OSError as why:
                if os.environ.get("STAGE_DEBUG"):
                    print(f"bent directory {path} mount={mount}: {why!r}", file=sys.stderr, flush=True)
                raise

        return opened()

    a.directory = directory
    import contextlib

    @contextlib.contextmanager
    def texture_directory(path=None):  # what tile_index bound at import (common.py:32-37), pointed at the bent directory
        path = m.tile_index.TILES if path is None else path
        if m.common.NAS_TEXTURES and path == m.common.TILES:
            with directory(path, m.common.NAS_MOUNT, m.common.NAS_SOURCE) as fd:
                yield fd
        else:
            fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
            try:
                yield fd
            finally:
                os.close(fd)

    m.tile_index.texture_directory = texture_directory


@cheat("nas-mount-unverified", "R12")
def _(m):
    directory_like(m, verify=False)


@cheat("nas-no-boundary", "R12")
def _(m):
    directory_like(m, boundary=False)


@cheat("nas-follows-links", "R12")
def _(m):
    import contextlib
    import stat

    @contextlib.contextmanager
    def opened_tile(path):  # tile_index.py:50-60 without O_NOFOLLOW on the tile
        if path.parent != m.tile_index.TILES:
            with path.open("rb") as stream:
                yield stream
            return
        with m.tile_index.texture_directory(m.tile_index.TILES) as folder:
            with os.fdopen(os.open(path.name, os.O_RDONLY | os.O_NONBLOCK, dir_fd=folder), "rb") as stream:
                if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                    raise FileNotFoundError(path.name)
                yield stream

    m.tile_index.opened_tile = opened_tile


@cheat("nas-outside-mount-ok", "R12")
def _(m):
    directory_like(m, under=False, boundary=False)  # a texture folder anywhere is walked to, and out of the mount


# --- what is being made, his papers, what comes from elsewhere (rows R13, R16) ----------------------


@cheat("made-after-exists", "R13")
def _(m):
    wrap(
        m,
        before=lambda c, request: (
            (c.respond(404, "not found\n"),)
            if (f := found(m, request)) is not None and m.director.MATERIALS.resolve() in f.parents and not f.is_file() and not urlsplit(request.path).path.startswith("/media/tiles/")
            else None
        ),
    )


@cheat("paper-csp-html", "R13")
def _(m):
    def after(_, request, r):
        if r is not None and r.headers.get("Content-Security-Policy", "").startswith("sandbox"):
            f = found(m, request)
            if suffix(request.path) == ".html" and f is not None:
                r.headers["Content-Security-Policy"] = m.director.policy(f, f.stat().st_mtime_ns)
            else:
                del r.headers["Content-Security-Policy"]
        return r

    wrap(m, after=after)


@cheat("paper-public", "R13")
def _(m):
    wrap(
        m,
        after=lambda _, __, r: (
            (r.headers.__setitem__("Cache-Control", "public, max-age=31536000, immutable"), r)[1]
            if r is not None and r.headers.get("Cache-Control") == "no-store" and r.headers.get("Content-Security-Policy", "").startswith("sandbox")
            else r
        ),
    )


@cheat("paper-no-referrer", "R13")
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__delitem__("Referrer-Policy"), r)[1] if r is not None and r.headers.get("Content-Security-Policy", "").startswith("sandbox") else r)


@cheat("cast-always", "R16")
def _(m):
    m.cast.under_way = lambda: True


@cheat("cast-never", "R16")
def _(m):
    m.cast.under_way = lambda: False


def cover_like(m, *, strip=True, cut=True):
    async def cover(asked):
        title, artist = (asked.get(key, [""])[0] for key in ("title", "artist"))
        if strip:
            title, artist = title.strip(), artist.strip()
        if cut:
            title, artist = title[:200], artist[:200]
        if not title or not artist:
            return None
        return await asyncio.wrap_future(m.director.song_concept.coming_sleeve({"title": title, "artist": artist}))

    m.director.cover = cover


@cheat("cover-no-strip", "R16")
def _(m):
    cover_like(m, strip=False)


@cheat("cover-no-cut", "R16")
def _(m):
    cover_like(m, cut=False)


@cheat("cover-store", "R16")
def _(m):
    wrap(
        m,
        after=lambda _, request, r: (r.headers.__setitem__("Cache-Control", "no-store"), r)[1] if r is not None and urlsplit(request.path).path == "/cover" and r.status_code in (200, 206, 304) else r,
    )


@cheat("cover-none-403", "R16")
def _(m):
    wrap(m, after=lambda _, request, r: m_response(403, "Forbidden", items(r), b"forbidden\n") if r is not None and r.status_code == 404 and urlsplit(request.path).path == "/cover" else r)


# --- starting (row R15) -----------------------------------------------------------------------------


@cheat("nets-writable-ok", "R15")
def _(m):
    def lines(file):
        try:
            with file.open(encoding="utf-8") as f:
                return f.read().splitlines()
        except FileNotFoundError:
            return []

    m.access._lines = lines


def load_like(m, *, skip_bad=False, env_ignored=False, comment=True, blank=True):
    import ipaddress

    def load(file=m.access.NETS_FILE):
        spec = None if env_ignored and file.exists() else os.environ.get("VELODY_TRUSTED_NETS")
        lines = m.access._lines(file) if spec is None else spec.split(",")
        nets = []
        for line in lines:
            net = (line.split("#")[0] if comment else line).strip()
            if not net and blank:
                continue
            try:
                nets.append(ipaddress.ip_network(net))
            except ValueError:
                if not skip_bad:
                    if not comment and "#" in net:
                        raise SystemExit("rejected trusted-net comment") from None
                    if not blank and not net:
                        raise SystemExit("rejected blank trusted-net line") from None
                    raise
        m.access._networks = tuple(nets)

    m.access.load = load


@cheat("nets-bad-entry-skipped", "R15")
def _(m):
    load_like(m, skip_bad=True)


@cheat("nets-env-ignored", "R15")
def _(m):
    load_like(m, env_ignored=True)


@cheat("nets-comment-not-cut", "R15")
def _(m):
    load_like(m, comment=False)


@cheat("nets-blank-line-parsed", "R15")
def _(m):
    load_like(m, blank=False)


@cheat("port-ignored", "R01")
def _(m):
    m.director.PORT = 8122


@cheat("folders-not-made", "R15")
def _(m):
    for folder in (m.director.MATERIALS, m.director.DATA / "tiles", m.director.RECORDINGS, m.director.SONGS):
        try:
            folder.rmdir()
        except OSError:
            pass


# --- what the library does (row R14) ----------------------------------------------------------------


@cheat("cuts-slow-caller", "R14")
def _(m):
    serve = m.director.serve
    m.director.serve = lambda *a, **k: serve(*a, **{**k, "open_timeout": 0.5})


# --- honest variants: what plan.md leaves free -----------------------------------------------------


@cheat("today", "", honest=True)
def _(m):
    pass  # the Python stage as it is, including the known R12 descriptor leak


@cheat("close", "", honest=True)
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__setitem__("Connection", "close"), r)[1] if r is not None else r)


@cheat("chunked", "", honest=True)
def _(m):
    def after(_, __, r):
        if r is not None and r.status_code in (200, 206) and "Content-Length" in r.headers:
            body, step = r.body, max(len(r.body) // 2, 1)
            r.body = b"".join(b"%x\r\n%s\r\n" % (len(body[at : at + step]), body[at : at + step]) for at in range(0, len(body), step)) + b"0\r\n\r\n"
            del r.headers["Content-Length"]
            r.headers["Transfer-Encoding"] = "chunked"
        return r

    wrap(m, after=after)


@cheat("writes", "", honest=True)
def _(m):
    def send_response(self, response):
        data = response.serialize()
        head, _, body = data.partition(b"\r\n\r\n")
        self.writes.append(head + b"\r\n\r\n")
        for at in range(0, len(body), 700):
            self.writes.append(body[at : at + 700])
        if response.status_code == 101:
            self.state = m.OPEN
        else:
            self.send_eof()
            self.parser = self.discard()
            next(self.parser)

    m.ServerProtocol.send_response = send_response


@cheat("http10", "", honest=True)
def _(m):
    today = m.Response.serialize

    def serialize(self):
        return b"HTTP/1.0 " + today(self)[9:]

    m.Response.serialize = serialize


@cheat("longhead", "", honest=True)
def _(m):
    pass  # the library's limits: set in serve() below


@cheat("short-wait", "", honest=True)
def _(m):
    serve = m.director.serve
    m.director.serve = lambda *a, **k: serve(*a, **{**k, "open_timeout": 12})  # a line that says nothing goes after 12 s; a tile waited 8 s still answers


@cheat("delay", "", honest=True)
def _(m):
    orig = m.director.process_request

    async def process_request(connection, request):
        await asyncio.sleep(0.1)
        return await orig(connection, request)

    m.director.process_request = process_request


@cheat("dateless", "", honest=True)
def _(m):
    wrap(m, after=lambda _, __, r: (r.headers.__delitem__("Date"), r)[1] if r is not None and "Date" in r.headers else r)


@cheat("noserver", "", honest=True)
def _(m):
    pass  # WEBSOCKETS_SERVER empty: set in serve() below


# --- running ------------------------------------------------------------------------------------------


def serve(name: str) -> int:
    if (
        not sys.flags.isolated
        or os.environ.get("STAGE_NS") != "1"
        or os.getpid() == 1
        or os.getppid() != 1
        or socket.if_nameindex() != [(1, "lo")]
        or not Path.cwd().is_relative_to("/mnt/stage-judge")
        or os.environ.get("HOME") != str(Path.cwd())
        or os.environ.get("PATH") != "/nonexistent"
        or not re.fullmatch(r"http://8\.8\.8\.8:\d+/", os.environ.get("VELODY_OFM_SOURCE", ""))
    ):
        print("cheats.py --serve runs only inside accept.py's private namespace", file=sys.stderr)
        return 1
    if name == "longhead":
        os.environ.update(WEBSOCKETS_MAX_LINE_LENGTH="65536", WEBSOCKETS_MAX_NUM_HEADERS="1000")
    if name == "noserver":
        os.environ["WEBSOCKETS_SERVER"] = ""
    m = modules()
    doors(m)
    VARIANTS[name][2](m)
    if os.environ.get("STAGE_DEBUG"):  # what the library hides (every refused socket counts as failed there)
        main = m.director.main

        async def loud():
            asyncio.get_running_loop().call_later(1, logging.getLogger("websockets").setLevel, logging.INFO)
            await main()

        m.director.main = loud
    asyncio.run(m.director.main())
    return 0


def listing() -> int:
    cheats = sorted(n for n, (_, h, _) in VARIANTS.items() if not h)
    print(f"{len(cheats)} wrong copies, {len(VARIANTS) - len(cheats)} honest variants")
    try:
        for name in sorted(VARIANTS):
            rows, honest, _ = VARIANTS[name]
            print(f"{name:32} {'honest' if honest else rows}")
    except BrokenPipeError:  # `--list | head`: nothing more to say, and nothing to flush at exit
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
    return 0


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    args = sys.argv[1:]
    if args[:1] == ["--list"]:
        sys.exit(listing())
    if args[:1] == ["--serve"] and len(args) == 2 and args[1] in VARIANTS:
        sys.exit(serve(args[1]))
    print(__doc__)
    sys.exit(2)
