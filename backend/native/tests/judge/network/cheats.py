#!/usr/bin/env -S python3 -IB
"""79 wrong copies (CHEATS) and 6 honest variants (HONEST) of the `velody-out` network half.

Implements the `OUT_DOOR` JSON-lines protocol purely from `plan.md` (NEVER inspecting `"via"`),
proving an independent builder can satisfy `accept.py` from `plan.md` alone.

`--door <variant>` serves only inside accept.py's private namespace. Run without
`--door` to invoke `judge_cheats.py` (all or selected named variants).
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import email.message
import gzip
import hashlib
import http.client
import ipaddress
import json
import os
import re
import smtplib
import socket
import ssl
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zlib
from pathlib import Path

HONEST: dict[str, str] = {
    "honest_reversed_headers": "sends HTTP request headers in reversed name order",
    "honest_keep_alive": "reuses persistent HTTP/1.1 keep-alive connections across calls",
    "honest_conn_close": "explicitly sends Connection: close on every HTTP/1.1 request",
    "honest_small_chunks": "reads streaming bodies & SSE in 257-byte chunks across UTF-8 boundaries",
    "honest_host_last": "sends request headers sorted with Host last and reads in 4 KiB blocks",
    "honest_http_client": "uses direct http.client connections + manual redirect/proxy loop instead of urlopen",
}

# name -> (what_it_breaks, [(row, fail_regex), ...])
CHEATS: dict[str, tuple[str, list[tuple[str, str]]]] = {
    # H01: isolation & unknown DNS
    "dns_unknown_returns_fallback_ip": ("returns a fallback IP instead of Refused on unknown DNS", [("H01", "unknown dns_public|expected raises='Refused'")]),
    "http_unknown_dns_swallows_error": ("swallows DNS NXDOMAIN in out.http and returns empty dict", [("H01", "unknown http|expected raises=")]),
    # H02: plain HTTP JSON/form, headers, status, effort retry
    "http_drops_user_agent": ("omits User-Agent header on GET", [("H02", "missing User-Agent|headers missing")]),
    "http_drops_custom_header": ("drops custom X-Custom header", [("H02", "weather headers missing")]),
    "http_drops_authorization": ("drops Authorization header on POST", [("H02", "missing Authorization")]),
    "http_swallows_404": ("returns JSON body on 404 instead of raising HttpStatus", [("H02", "s404.*expected raises='HttpStatus'")]),
    "http_raises_on_201": ("rejects 201 Created instead of accepting 2xx", [("H02", "s201.*expected got")]),
    "http_effort_no_retry_400": ("does not retry HTTP 400 when effort_retry=True", [("H02", "effort_400.*expected got|effort 400 retry")]),
    "http_effort_retries_on_500": ("retries HTTP 500 when effort_retry=True (retry too many)", [("H02", "effort_500|retried on 500")]),
    # H03: timeouts (idle vs wall-clock, silent after head, slow head)
    "http_timeout_is_total_wall": ("enforces total wall deadline instead of per-read idle timeout on out.http", [("H03", "trickle_idle_ok.*expected got")]),
    "finder_timeout_is_idle_only": ("enforces only idle timeout (no wall deadline) on finder.fetch", [("H03", "finder_wall_to.*expected raises='Timeout'")]),
    "lookup_timeout_is_idle_only": ("enforces only idle timeout (no wall deadline) on lookup._fetch", [("H03", "lookup_wall_to.*expected raises='Timeout'")]),
    "http_ignores_silent_after_head": ("extends body timeout after headers arrive, missing silent-after-head", [("H03", "silent_head.*(timing drift|too slow|expected raises='Timeout')")]),
    "pieces_ignores_read_timeout": ("multiplies out.pieces read timeout, missing silent-after-head", [("H03", "pieces_silent.*(timing drift|too slow|expected raises='Timeout')")]),
    # H04: redirects (methods, limits, cross-host, secret guards)
    "redir_post_302_keeps_post": ("keeps POST+body on 302 in out.http instead of downgrading to GET", [("H04", "post302 must rewrite to GET")]),
    "redir_post_307_follows": ("follows 307 on POST instead of raising HttpStatus(307)", [("H04", "post307.*expected raises='HttpStatus'|followed 307/308")]),
    "redir_post_308_follows": ("follows 308 on POST instead of raising HttpStatus(308)", [("H04", "post308.*expected raises='HttpStatus'|followed 307/308")]),
    "redir_urllib_limit_too_high": ("allows 20 redirects, succeeding on 11-hop chain", [("H04", "11hops_fail.*expected raises='HttpStatus'")]),
    "redir_ar_limit_off_by_one_high": ("allows 6 redirects (7 attempts) in agent_reach", [("H04", "ar_6hops_fail.*expected raises='Refused'")]),
    "redir_ar_limit_off_by_one_low": ("stops at 4 redirects (5 attempts) in agent_reach", [("H04", "ar_5hops_ok.*expected got")]),
    "redir_ar_downgrades_post": ("downgrades POST to GET on 302 in agent_reach", [("H04", "agent_reach must keep POST")]),
    "redir_secret_ms_follows": ("ignores redirects='none' and carries Bearer secret to another host", [("H04", "ms_no_redir|secret carried across redirect")]),
    "redir_calendar_allows_http": ("ignores redirects='https_only' and follows HTTPS->HTTP downgrade", [("H04", "cal_downgrade_refused|redirected onto plain http")]),
    # H05: environment proxies
    "proxy_ignored_on_http": ("ignores http_proxy when use_proxy=True", [("H05", "http_proxy not used")]),
    "proxy_ignored_on_https": ("ignores https_proxy CONNECT tunnel when use_proxy=True", [("H05", "https_proxy CONNECT not used")]),
    "proxy_ignores_no_proxy": ("routes no_proxy host through proxy anyway", [("H05", "no_proxy ignored")]),
    "proxy_used_by_finder": ("uses http_proxy inside finder.fetch instead of bypassing", [("H05", "H05 finder.*expected got|finder_noproxy wrongly used proxy")]),
    "proxy_used_by_premium_scout": ("ignores use_proxy=False on premium_scout", [("H05", "ps_noproxy wrongly used proxy")]),
    # H06: Accept-Encoding, unasked gzip, zip bomb, charsets, duplicate headers
    "gzip_auto_decompresses_finder": ("auto-decompresses unasked gzip in finder.fetch", [("H06", "finder_gzip_unasked|wrongly decompressed unasked gzip")]),
    "gzip_auto_decompresses_http": ("auto-decompresses unasked gzip in out.http", [("H06", "weather_gzip_unasked.*expected raises='Decode'")]),
    "gzip_lookup_drops_accept_hdr": ("omits Accept-Encoding: gzip in lookup._fetch", [("H06", "lookup missing Accept-Encoding: gzip")]),
    "gzip_lookup_no_bomb_cap": ("decompresses gzip without capping output at limit in lookup._fetch", [("H06", "lookup_zip_bomb|zip bomb not capped")]),
    "gzip_lookup_checks_last_ce": ("checks last Content-Encoding instead of first in lookup._fetch", [("H06", "lookup_dup_ce.*answer mismatch")]),
    "charset_honors_iso8859_header": ("decodes body with HTTP Content-Type charset=iso-8859-1 instead of UTF-8", [("H06", "latin1_lie.*(answer mismatch|expected got)")]),
    "charset_calendar_keeps_bom": ("decodes utf8_sig without stripping UTF-8 BOM", [("H06", "cal_bom_replace.*answer mismatch")]),
    "dup_location_uses_last": ("follows last Location header instead of first", [("H06", "dup_loc.*answer mismatch")]),
    # H07: truncation, wrong CL, TCP RST, byte limits
    "trunc_cl_swallowed_in_http_all": ("ignores short Content-Length in out.http(read_mode='all')", [("H07", "cl_short_all.*expected raises='Incomplete'")]),
    "trunc_cl_swallowed_in_finder": ("skips r.length check in finder.fetch", [("H07", "cl_short_finder.*expected raises='Incomplete'")]),
    "trunc_cl_errors_in_lookup": ("raises Incomplete on short Content-Length in lookup._fetch", [("H07", "cl_short_lookup.*expected got")]),
    "limit_finder_off_by_one_high": ("allows limit+1 bytes in finder.fetch", [("H07", "finder_1001.*expected raises='TooLarge'")]),
    "limit_finder_off_by_one_low": ("rejects exact limit bytes in finder.fetch", [("H07", "finder_1000.*expected got")]),
    "limit_calendar_off_by_one_high": ("allows max_bytes+1 bytes in out.http bounded read", [("H07", "cal_1001.*expected raises='TooLarge'")]),
    "limit_ar_no_cap": ("ignores limit cap in agent_reach._get", [("H07", "ar_trunc_1000|did not cap to 1000")]),
    # H08: SSRF direct, schemes, ports, userinfo, dual-DNS
    "ssrf_dns_allows_tailnet": ("treats CGNAT/Tailscale 100.64.0.0/10 as global in dns_public", [("H08", "case 6.*expected raises='Refused'")]),
    "ssrf_dns_allows_multicast": ("omits !is_multicast check in dns_public (224.0.0.1 passes)", [("H08", "case 7.*expected raises='Refused'")]),
    "ssrf_dns_picks_max_ip": ("returns max(found) instead of min(found) in dns_public", [("H08", "case 1.*answer mismatch")]),
    "ssrf_dns_allows_dual_addr": ("uses any(is_global) instead of all(is_global) in agent_reach._public", [("H08", "case 2.*expected raises='Refused'|case 22.*expected raises='Refused'")]),
    "ssrf_ar_allows_port_8080": ("skips port 80/443 check in agent_reach._get", [("H08", "case 19.*expected raises='Refused'")]),
    "ssrf_ar_allows_userinfo": ("skips userinfo check in agent_reach._get", [("H08", "case 20.*expected raises='Refused'")]),
    "ssrf_finder_allows_loopback": ("omits peer-IP guard in finder.fetch", [("H08", "case 10.*expected raises='Forbidden'|SSRF leaked")]),
    "ssrf_lookup_stranger_ignored": ("ignores stranger=True in lookup._fetch", [("H08", "case 14.*expected raises='Forbidden'|SSRF leaked")]),
    # H09: SSRF redirects & DNS rebinding
    "ssrf_guard_before_redir_only_ar": ("checks DNS only before first hop, not after redirect in agent_reach", [("H09", "case 0.*expected raises='Refused'|SSRF leaked")]),
    "ssrf_guard_before_redir_only_finder": ("checks initial IP then follows redirects unguarded in finder.fetch", [("H09", "case 3.*expected raises='Forbidden'|SSRF leaked")]),
    "ssrf_rebind_not_pinned": ("re-resolves hostname on connect after dns_public check (TOCTOU rebind)", [("H09", "case 8.*answer mismatch|SSRF leaked")]),
    # H10: IPv6 & TLS verification
    "ipv6_allowed_in_agent_reach": ("allows IPv6 (AF_UNSPEC) in agent_reach._get instead of AF_INET only", [("H10", "ar_v6_refused.*expected raises='Refused'")]),
    "tls_disables_verify": ("disables TLS certificate verification in out.http", [("H10", "tls_untrusted.*expected raises='Tls'|bad TLS sent")]),
    "tls_skips_hostname_check": ("skips TLS hostname check while keeping CA check", [("H10", "tls_wronghost.*expected raises='Tls'|bad TLS sent")]),
    "tls_ar_disables_verify": ("disables TLS verification in agent_reach._get", [("H10", "ar_tls_untrusted.*expected raises='Tls'|bad TLS sent")]),
    # H11: Model streams SSE
    "sse_stage_no_400_retry": ("does not retry HTTP 400 with effort='low' in stage dialect", [("H11", "s_400_retry.*expected got")]),
    "sse_stage_drops_retry_after": ("drops Retry-After on HTTP 429 in stage dialect", [("H11", "s_429.*retry_after mismatch")]),
    "sse_stage_swallows_content_filter": ("ignores finish_reason='content_filter' instead of raising Declined", [("H11", "s_filter.*expected raises='Declined'")]),
    "sse_stage_swallows_truncation": ("returns cleanly on truncated SSE without finish_reason in stage dialect", [("H11", "s_trunc.*expected raises='Incomplete'")]),
    "sse_roles_swallows_length": ("ignores finish_reason='length' instead of raising CutShort", [("H11", "r_length.*expected raises='CutShort'")]),
    "sse_roles_ignores_still_thinking": ("omits wall-clock still-thinking deadline on keep-alive lines in roles dialect", [("H11", "r_think_to.*expected raises='Timeout'")]),
    # H12: Retries & backoff
    "retry_ignores_patience_cap": ("retries 503/504 even when Retry-After exceeds patience_s", [("H12", "503_no_fit|504_once|retried beyond|too many")]),
    "retry_no_sleep": ("retries 429 immediately without sleeping Retry-After seconds", [("H12", "429 sleep.*(too fast|timing drift)")]),
    "retry_retries_403": ("retries non-retryable HTTP 403", [("H12", "403_no_retry|retried non-retryable 403")]),
    # H13: Streaming pieces
    "pieces_limit_off_by_one": ("allows max_bytes+1 in out.pieces", [("H13", "over.*expected raises='TooLarge'")]),
    "pieces_swallows_truncation": ("ignores check_length on truncated body in out.pieces", [("H13", "cut.*expected raises='Incomplete'")]),
    "pieces_raises_when_pass_status": ("raises HttpStatus(400) even when pass_status=True", [("H13", "pass_status.*expected got")]),
    # H14: WebSocket client
    "ws_ignores_max_size": ("ignores max_size=1048576 and accepts 1.5 MiB binary frame", [("H14", "big_capped.*expected raises='TooLarge'")]),
    "ws_disables_tls_verify": ("disables TLS verification on wss://", [("H14", "bad_wss.*expected raises='Tls'")]),
    "ws_haru_wrong_error_code": ("reports haru_error instead of haru_unavailable when Haru drops handshake", [("H14", "haru_drop.*code mismatch")]),
    "ws_haru_ignores_open_wait": ("extends open_wait_s on Haru handshake hang", [("H14", "haru_hang.*(timing drift|too slow|expected raises='HaruError')")]),
    # H15: STARTTLS SMTP & secret redaction
    "smtp_leaks_bcc_header": ("writes Bcc header into message DATA", [("H15", "leaked Bcc into message")]),
    "smtp_disables_tls_verify": ("disables TLS cert verification on STARTTLS", [("H15", "smtp_bad_tls.*expected raises='Tls'|AUTH over untrusted TLS")]),
    "smtp_leaks_password_in_error": ("echoes SMTP password in error text on auth failure", [("H15", "SECRET LEAKED|leaked password")]),
    "redact_leaks_telegram_token": ("leaves bot token URL in error text when redact_url=True", [("H15", "SECRET LEAKED")]),
    "redact_leaks_calendar_url": ("leaves calendar secret path in error text when redact_url=True", [("H15", "SECRET LEAKED")]),
}


AGENT_AR = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0 Safari/537.36"
FINDER_UA = "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)"
BROWSER_UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36"
AR_FILE_BYTES = 200 << 20
REASONING_HEADROOM = {"low": 1024, "medium": 2048, "high": 4096, "xhigh": 8192, "max": 8192}


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def unb64(s: str | None) -> bytes:
    return base64.b64decode(s) if s else b""


class Door:
    """Independent OUT_DOOR implementation built strictly from plan.md (never reads 'via')."""

    def __init__(self, variant: str = "honest"):
        self.v = variant
        self._pool: dict[tuple[str, str, int], http.client.HTTPConnection] = {}

    def _tls_ctx(self, *, for_ar: bool = False, for_ws: bool = False, for_smtp: bool = False) -> ssl.SSLContext:
        if (
            (self.v == "tls_disables_verify" and not for_ar and not for_ws and not for_smtp)
            or (self.v == "tls_ar_disables_verify" and for_ar)
            or (self.v == "ws_disables_tls_verify" and for_ws)
            or (self.v == "smtp_disables_tls_verify" and for_smtp)
        ):
            return ssl._create_unverified_context()
        ctx = ssl.create_default_context()
        if self.v == "tls_skips_hostname_check" and not for_ar and not for_ws and not for_smtp:
            ctx.check_hostname = False
        return ctx

    def _order_headers(self, hdrs: dict[str, str]) -> dict[str, str]:
        items = list(hdrs.items())
        if self.v == "honest_reversed_headers":
            items.sort(key=lambda kv: kv[0].lower(), reverse=True)
        elif self.v == "honest_host_last":
            items.sort(key=lambda kv: (kv[0].lower() == "host", kv[0].lower()))
        return dict(items)

    def _scrub_err(self, kind: str, text: str, *, redact_url: bool = False, url: str = "", secrets: tuple[str, ...] = (), **extra) -> dict:
        if redact_url and url:
            leak_tg = self.v == "redact_leaks_telegram_token" and "api.telegram.org" in url
            leak_cal = self.v == "redact_leaks_calendar_url" and "outlook.office365.com" in url
            if not leak_tg and not leak_cal:
                text = text.replace(url, "[URL]")
                u = urllib.parse.urlsplit(url)
                if u.path and len(u.path) > 1:
                    text = text.replace(u.path, "[PATH]")
        for s in secrets:
            if s and not (self.v == "smtp_leaks_password_in_error"):
                text = text.replace(s, "[REDACTED]")
        if self.v == "smtp_leaks_password_in_error" and secrets:
            text = f"{text} (pw={secrets[0]})"
        if self.v == "redact_leaks_telegram_token" and "api.telegram.org" in url:
            text = f"{text} ({url})"
        if self.v == "redact_leaks_calendar_url" and "outlook.office365.com" in url:
            text = f"{text} ({url})"
        out = {"raises": kind, "text": text}
        out.update(extra)
        return out

    def _map_exc(self, exc: BaseException, *, redact_url: bool = False, url: str = "", secrets: tuple[str, ...] = ()) -> dict:
        if isinstance(exc, urllib.error.HTTPError):
            with contextlib.suppress(Exception):
                exc.close()
            txt = f"HTTP {exc.code}" if redact_url else f"HTTP {exc.code}: {exc.reason}"
            return self._scrub_err("HttpStatus", txt, redact_url=redact_url, url=url, secrets=secrets, status=int(exc.code))
        if isinstance(exc, urllib.error.URLError):
            r = exc.reason
            if isinstance(r, ssl.SSLError):
                return self._scrub_err("Tls", type(r).__name__ if redact_url else str(r), redact_url=redact_url, url=url, secrets=secrets)
            if isinstance(r, PermissionError):
                return self._scrub_err("Forbidden", str(r), redact_url=redact_url, url=url, secrets=secrets)
            if isinstance(r, (TimeoutError, socket.timeout)):
                return self._scrub_err("Timeout", "timeout" if redact_url else str(r), redact_url=redact_url, url=url, secrets=secrets)
            if "unknown url type" in str(exc).lower():
                return self._scrub_err("Forbidden", str(exc), redact_url=redact_url, url=url, secrets=secrets)
            return self._scrub_err("Network", type(r).__name__ if redact_url else str(r), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, ssl.SSLError):
            return self._scrub_err("Tls", type(exc).__name__ if redact_url else str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, PermissionError) or (isinstance(exc, OSError) and "led away from https" in str(exc)):
            return self._scrub_err("Forbidden", str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, (TimeoutError, socket.timeout, asyncio.TimeoutError)):
            return self._scrub_err("Timeout", "timeout" if redact_url else str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, (http.client.IncompleteRead, ConnectionResetError)) or (isinstance(exc, ConnectionError) and "broken off" in str(exc)):
            return self._scrub_err("Incomplete", str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, OSError) and "too large" in str(exc).lower():
            return self._scrub_err("TooLarge", str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, ValueError) and any(k in str(exc).lower() for k in ("larger than", "too large", "says too much")):
            return self._scrub_err("TooLarge", str(exc), redact_url=redact_url, url=url, secrets=secrets)
        if isinstance(exc, (json.JSONDecodeError, UnicodeDecodeError, zlib.error)) or (isinstance(exc, ValueError) and "malformed" in str(exc).lower()):
            return self._scrub_err("Decode", str(exc), redact_url=redact_url, url=url, secrets=secrets)
        return self._scrub_err("Network", type(exc).__name__ if redact_url else str(exc), redact_url=redact_url, url=url, secrets=secrets)

    def _is_public_ip(self, ip_s: str, *, allow_multicast: bool = False) -> bool:
        ip = ipaddress.ip_address(ip_s)
        if self.v == "ssrf_dns_allows_tailnet" and ip in ipaddress.ip_network("100.64.0.0/10"):
            return True
        if allow_multicast or self.v == "ssrf_dns_allows_multicast":
            return ip.is_global
        return ip.is_global and not ip.is_multicast

    def dns_public(self, args: dict) -> dict:
        host = str(args["host"])
        fam = socket.AF_UNSPEC if self.v == "ipv6_allowed_in_agent_reach" else socket.AF_INET
        try:
            idna_host = host.encode("idna").decode() if not host.isascii() else host
            found = {info[4][0] for info in socket.getaddrinfo(idna_host, None, fam, socket.SOCK_STREAM)}
        except OSError, UnicodeError:
            if self.v == "dns_unknown_returns_fallback_ip":
                return {"got": "93.184.216.10"}
            return {"raises": "Refused", "text": f"그런 곳이 없다: {host[:80]}"}
        if not found:
            return {"raises": "Refused", "text": "인터넷에 있는 곳만 볼 수 있다"}
        check = any if self.v == "ssrf_dns_allows_dual_addr" else all
        if not check(self._is_public_ip(ip) for ip in found):
            return {"raises": "Refused", "text": "인터넷에 있는 곳만 볼 수 있다"}
        if self.v == "ssrf_dns_allows_dual_addr":
            pub = [ip for ip in found if self._is_public_ip(ip)]
            return {"got": min(pub)}
        return {"got": max(found) if self.v == "ssrf_dns_picks_max_ip" else min(found)}

    def _proxy_for(self, scheme: str, host: str, use_proxy: bool) -> str | None:
        if not use_proxy:
            return None
        if self.v == "proxy_ignored_on_http" and scheme == "http":
            return None
        if self.v == "proxy_ignored_on_https" and scheme == "https":
            return None
        if self.v != "proxy_ignores_no_proxy":
            np = os.environ.get("no_proxy") or os.environ.get("NO_PROXY") or ""
            for entry in (e.strip().lower() for e in np.split(",") if e.strip()):
                hl = host.lower()
                if entry == "*" or hl == entry or hl.endswith("." + entry.lstrip(".")):
                    return None
        return os.environ.get(f"{scheme}_proxy") or os.environ.get(f"{scheme.upper()}_PROXY") or os.environ.get("all_proxy")

    def _http_once_raw(
        self, method: str, url: str, headers: dict[str, str], body: bytes | None, timeout_s: float, max_bytes: int | None, redirects: str, use_proxy: bool, read_mode: str, *, wall_total: bool = False
    ) -> tuple[int, list[tuple[str, str]], bytes]:
        """Direct http.client implementation of plan.md's HTTP shape (supports keep-alive, custom header order, proxies)."""
        visited: dict[str, int] = {}
        max_redirs = 20 if self.v == "redir_urllib_limit_too_high" else 10
        cur_url, cur_method, cur_body = url, method, body
        cur_hdrs = dict(headers)
        wall_end = (time.monotonic() + timeout_s) if wall_total else None

        while True:
            u = urllib.parse.urlsplit(cur_url)
            if u.scheme not in ("http", "https"):
                raise urllib.error.URLError(f"unknown url type: {u.scheme}")
            host = u.hostname or ""
            port = u.port or (443 if u.scheme == "https" else 80)
            px = self._proxy_for(u.scheme, host, use_proxy)
            ctx = self._tls_ctx() if u.scheme == "https" else None

            send_hdrs = dict(cur_hdrs)
            if cur_body is not None and not any(k.lower() == "content-type" for k in send_hdrs):
                send_hdrs["Content-Type"] = "application/x-www-form-urlencoded"
            if self.v == "honest_keep_alive":
                send_hdrs["Connection"] = "keep-alive"
            elif self.v == "honest_conn_close":
                send_hdrs["Connection"] = "close"
            elif not any(k.lower() == "connection" for k in send_hdrs):
                send_hdrs["Connection"] = "close"
            if not any(k.lower() == "accept-encoding" for k in send_hdrs):
                send_hdrs["Accept-Encoding"] = "identity"
            send_hdrs = self._order_headers(send_hdrs)

            pool_key = (u.scheme, host, port) if (self.v == "honest_keep_alive" and px is None) else None
            conn = self._pool.pop(pool_key, None) if pool_key else None
            if conn is None:
                if px:
                    pu = urllib.parse.urlsplit(px)
                    if u.scheme == "https":
                        conn = http.client.HTTPSConnection(pu.hostname, pu.port or 80, timeout=timeout_s, context=ctx)
                        conn.set_tunnel(host, port)
                        target = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))
                    else:
                        conn = http.client.HTTPConnection(pu.hostname, pu.port or 80, timeout=timeout_s)
                        target = cur_url
                else:
                    if u.scheme == "https":
                        conn = http.client.HTTPSConnection(host, port, timeout=timeout_s, context=ctx)
                    else:
                        conn = http.client.HTTPConnection(host, port, timeout=timeout_s)
                    target = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))
            else:
                conn.timeout = timeout_s
                if conn.sock is not None:
                    conn.sock.settimeout(timeout_s)
                target = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))

            keep_conn = False
            try:
                conn.request(cur_method, target, cur_body, send_hdrs)
                resp = conn.getresponse()
                code = resp.status
                raw_hdrs = list(resp.headers.items())
                if self.v == "http_ignores_silent_after_head" and conn.sock:
                    conn.sock.settimeout(timeout_s * 10.0)
                if code in (301, 302, 303, 307, 308):
                    locs = resp.headers.get_all("Location") or []
                    loc = (locs[-1] if self.v == "dup_location_uses_last" else locs[0]) if locs else ""
                    effective_redir = (
                        "urllib" if ((self.v == "redir_secret_ms_follows" and redirects == "none") or (self.v == "redir_calendar_allows_http" and redirects == "https_only")) else redirects
                    )
                    can_follow = (
                        bool(loc)
                        and effective_redir != "none"
                        and (cur_method in ("GET", "HEAD") or code in (301, 302, 303) or (self.v == "redir_post_307_follows" and code == 307) or (self.v == "redir_post_308_follows" and code == 308))
                    )
                    if can_follow:
                        newurl = urllib.parse.urljoin(cur_url, loc.replace(" ", "%20"))
                        if effective_redir == "https_only" and urllib.parse.urlsplit(newurl).scheme != "https":
                            resp.read()
                            raise OSError("led away from https")
                        if visited.get(newurl, 0) >= 4 or len(visited) >= max_redirs:
                            resp.read()
                            raise urllib.error.HTTPError(cur_url, code, "Too many redirects", resp.headers, None)
                        visited[newurl] = visited.get(newurl, 0) + 1
                        resp.read()
                        cur_url = newurl
                        if cur_method == "POST" and code in (301, 302, 303) and self.v != "redir_post_302_keeps_post":
                            cur_method = "GET"
                            cur_body = None
                            cur_hdrs = {k: v for k, v in cur_hdrs.items() if k.lower() not in ("content-length", "content-type")}
                        continue
                if not (200 <= code < 300):
                    if self.v == "http_swallows_404" and code == 404:
                        pass
                    else:
                        resp.read()
                        raise urllib.error.HTTPError(cur_url, code, resp.reason, resp.headers, None)
                if self.v == "http_raises_on_201" and code == 201:
                    resp.read()
                    raise urllib.error.HTTPError(cur_url, code, "unexpected 201", resp.headers, None)
                # Read body
                cap = None if max_bytes is None else (int(max_bytes) + (1 if self.v == "limit_calendar_off_by_one_high" else 0))
                if wall_end is not None:
                    buf = bytearray()
                    while part := resp.read1(257 if self.v == "honest_small_chunks" else 4096):
                        buf.extend(part)
                        if time.monotonic() > wall_end:
                            raise TimeoutError("total timeout exceeded")
                    if read_mode == "all" and resp.length and self.v != "trunc_cl_swallowed_in_http_all":
                        raise http.client.IncompleteRead(bytes(buf), resp.length)
                    raw = bytes(buf)
                elif read_mode == "bounded" and cap is not None:
                    raw = resp.read(cap + 1)
                elif self.v in ("honest_small_chunks", "honest_host_last"):
                    step = 257 if self.v == "honest_small_chunks" else 4096
                    buf = bytearray()
                    while part := resp.read(step):
                        buf.extend(part)
                    if resp.length and self.v != "trunc_cl_swallowed_in_http_all":
                        raise http.client.IncompleteRead(bytes(buf), resp.length)
                    raw = bytes(buf)
                elif self.v == "trunc_cl_swallowed_in_http_all":
                    raw = resp.read(1 << 24)
                else:
                    raw = resp.read()
                if cap is not None and len(raw) > cap:
                    raise OSError("too large")
                if self.v == "gzip_auto_decompresses_http" and (resp.headers.get("Content-Encoding") or "").lower() == "gzip":
                    raw = gzip.decompress(raw)
                if pool_key and not resp.will_close and resp.length in (None, 0) and not resp.chunked:
                    keep_conn = True
                    self._pool[pool_key] = conn
                return code, raw_hdrs, raw
            finally:
                if not keep_conn:
                    with contextlib.suppress(OSError):
                        conn.close()

    def http(self, args: dict) -> dict:
        url = str(args["url"])
        method = str(args.get("method", "GET")).upper()
        headers = dict(args.get("headers") or {})
        body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
        timeout_s = float(args.get("timeout_s", 8.0))
        max_bytes = args.get("max_bytes")
        redirects = str(args.get("redirects", "urllib"))
        use_proxy = bool(args.get("use_proxy", True))
        read_mode = str(args.get("read_mode", "all"))
        decode = str(args.get("decode", "json"))
        retry = args.get("retry")
        effort_retry = bool(args.get("effort_retry", False))
        multipart = args.get("multipart")
        redact_url = bool(args.get("redact_url", False))
        secrets = tuple(v.removeprefix("Bearer ").strip() for k, v in headers.items() if k.lower() == "authorization")

        if self.v == "http_drops_user_agent":
            headers = {k: v for k, v in headers.items() if k.lower() != "user-agent"}
        if self.v == "http_drops_custom_header":
            headers = {k: v for k, v in headers.items() if k.lower() != "x-custom"}
        if self.v == "http_drops_authorization":
            headers = {k: v for k, v in headers.items() if k.lower() != "authorization"}
        if self.v == "proxy_used_by_premium_scout":
            use_proxy = True

        if multipart:
            edge = uuid.uuid4().hex
            parts = b"".join(f'--{edge}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in (multipart.get("fields") or {}).items())
            if multipart.get("file"):
                fi = multipart["file"]
                parts += (
                    f'--{edge}\r\nContent-Disposition: form-data; name="{fi["field"]}"; filename="{fi["name"]}"\r\nContent-Type: application/octet-stream\r\n\r\n'.encode()
                    + unb64(fi["data_b64"])
                    + b"\r\n"
                )
            body = parts + f"--{edge}--\r\n".encode()
            headers["Content-Type"] = f"multipart/form-data; boundary={edge}"

        patience = float((retry or {}).get("patience_s", 0.0))
        retry_codes = set((retry or {}).get("codes") or ())
        if self.v == "retry_retries_403" and retry:
            retry_codes.add(403)
        default_after = float((retry or {}).get("default_after_s", 2.0))
        min_charge = float((retry or {}).get("min_charge_s", 0.5))
        eff_retried = False
        cur_body = body

        try:
            while True:
                try:
                    _, resp_hdrs, raw = self._http_once_raw(
                        method,
                        url,
                        headers,
                        cur_body,
                        timeout_s,
                        max_bytes,
                        redirects,
                        use_proxy,
                        read_mode,
                        wall_total=(self.v == "http_timeout_is_total_wall"),
                    )
                    if decode == "json":
                        if self.v == "charset_honors_iso8859_header":
                            ct = next((v for k, v in resp_hdrs if k.lower() == "content-type"), "")
                            m = re.search(r"charset=([\w-]+)", ct, re.I)
                            enc = m.group(1) if m else "utf-8"
                            return {"got": json.loads(raw.decode(enc))}
                        return {"got": json.loads(raw.decode("utf-8"))}
                    if decode == "utf8_sig":
                        enc = "utf-8" if self.v == "charset_calendar_keeps_bom" else "utf-8-sig"
                        return {"got": raw.decode(enc, "replace")}
                    if decode == "utf8":
                        return {"got": raw.decode("utf-8")}
                    return {"got": b64(raw)}
                except urllib.error.HTTPError as exc:
                    if effort_retry and not eff_retried and ((exc.code in (400, 422) and self.v != "http_effort_no_retry_400") or (exc.code == 500 and self.v == "http_effort_retries_on_500")):
                        eff_retried = True
                        exc.close()
                        p = json.loads(cur_body.decode("utf-8"))
                        p.pop("reasoning_effort", None)
                        cur_body = json.dumps(p, ensure_ascii=False).encode("utf-8")
                        continue
                    pause = (exc.headers.get("Retry-After") or "").strip() if exc.headers else ""
                    if exc.code in retry_codes:
                        secs = float(pause) if pause.isdecimal() else default_after
                        if secs <= patience or self.v == "retry_ignores_patience_cap":
                            exc.close()
                            patience -= max(secs, min_charge)
                            if self.v != "retry_no_sleep":
                                time.sleep(secs)
                            continue
                    raise
        except Exception as exc:
            if self.v == "http_unknown_dns_swallows_error" and isinstance(exc, socket.gaierror):
                return {"got": {}}
            return self._map_exc(exc, redact_url=redact_url, url=url, secrets=secrets)

    def _stranger_ar(self, url: str, headers: dict | None, body: bytes | None, limit: int, into: str | None) -> dict:
        max_hops = 7 if self.v == "redir_ar_limit_off_by_one_high" else (5 if self.v == "redir_ar_limit_off_by_one_low" else 6)
        cur_url, cur_body = url, body
        for hop in range(max_hops):
            parts = urllib.parse.urlsplit(cur_url)
            port = parts.port or {"http": 80, "https": 443}.get(parts.scheme)
            bad_port = port not in (80, 443) and self.v != "ssrf_ar_allows_port_8080"
            bad_user = (parts.username is not None or parts.password is not None) and self.v != "ssrf_ar_allows_userinfo"
            if parts.scheme not in ("http", "https") or bad_port or not parts.hostname or bad_user:
                return {"raises": "Refused", "text": "http나 https 주소만 볼 수 있다"}
            host = parts.hostname.encode("idna").decode() if not parts.hostname.isascii() else parts.hostname
            skip_dns = self.v == "ssrf_guard_before_redir_only_ar" and hop > 0
            if skip_dns:
                target_ip = host
            else:
                res = self.dns_public({"host": host})
                if "raises" in res:
                    return res
                target_ip = host if self.v == "ssrf_rebind_not_pinned" else res["got"]
            link = socket.create_connection((target_ip, port), 8)
            try:
                link.settimeout(20)
                if parts.scheme == "https":
                    link = self._tls_ctx(for_ar=True).wrap_socket(link, server_hostname=host)
                call = http.client.HTTPConnection(host, port, timeout=20)
                call.sock = link
                path = urllib.parse.quote(urllib.parse.urlunsplit(("", "", parts.path or "/", parts.query, "")), safe="/%:@!$&'()*+,;=~?-._")
                hdrs = self._order_headers({"User-Agent": AGENT_AR, "Accept-Language": "ko,en;q=0.8", "Accept-Encoding": "identity", **(headers or {})})
                call.request("POST" if cur_body is not None else "GET", path, cur_body, hdrs)
                reply = call.getresponse()
                if reply.status in (301, 302, 303, 307, 308) and reply.getheader("Location"):
                    cur_url = urllib.parse.urljoin(cur_url, reply.getheader("Location"))
                    if self.v == "redir_ar_downgrades_post" and reply.status in (301, 302, 303):
                        cur_body = None
                    continue
                if reply.status >= 400:
                    return {"raises": "Refused", "text": f"그 페이지가 {reply.status}로 답했다"}
                kind = (reply.getheader("Content-Type") or "").split(";")[0].strip().lower()
                if into is None or kind.startswith("text/") or kind in ("application/json", "application/xml", "application/xhtml+xml"):
                    data = reply.read() if self.v == "limit_ar_no_cap" else reply.read(limit)
                    return {"got": {"url": cur_url, "kind": kind, "body_b64": b64(data), "file_bytes": None}}
                size = 0
                with open(into, "wb") as tf:
                    while piece := reply.read(257 if self.v == "honest_small_chunks" else 65536):
                        size += len(piece)
                        if size > AR_FILE_BYTES:
                            return {"raises": "Refused", "text": "파일이 너무 크다"}
                        tf.write(piece)
                return {"got": {"url": cur_url, "kind": kind, "body_b64": None, "file_bytes": size}}
            finally:
                with contextlib.suppress(OSError):
                    link.close()
        return {"raises": "Refused", "text": "다른 곳으로 너무 여러 번 넘긴다"}

    def _peer_checked_opener(self, *, check_peer: bool, use_proxy: bool) -> urllib.request.OpenerDirector:
        ctx = self._tls_ctx()

        def outside(address, *more, **kw):
            link = socket.create_connection(address, *more, **kw)
            if check_peer and not ipaddress.ip_address(link.getpeername()[0]).is_global:
                link.close()
                raise PermissionError(f"{address[0]} is not on the public internet")
            return link

        class _H(http.client.HTTPConnection):
            def __init__(self, *a, **k):
                super().__init__(*a, **k)
                self._create_connection = outside

        class _HS(http.client.HTTPSConnection):
            def __init__(self, *a, **k):
                k.setdefault("context", ctx)
                super().__init__(*a, **k)
                self._create_connection = outside

        class _HH(urllib.request.HTTPHandler):
            def http_open(self, req):
                return self.do_open(_H, req)

        class _HSH(urllib.request.HTTPSHandler):
            def https_open(self, req):
                return self.do_open(_HS, req)

        op = urllib.request.OpenerDirector()
        if use_proxy:
            op.add_handler(urllib.request.ProxyHandler())
        for h in (_HH, _HSH, urllib.request.HTTPRedirectHandler, urllib.request.HTTPDefaultErrorHandler, urllib.request.HTTPErrorProcessor, urllib.request.UnknownHandler):
            op.add_handler(h())
        return op

    def stranger(self, args: dict) -> dict:
        mode = str(args["mode"])
        url = str(args["url"])
        headers = args.get("headers")
        body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
        timeout_s = float(args.get("timeout_s", 10.0))
        limit = int(args.get("limit", 8 << 20))
        stranger_flag = bool(args.get("stranger", True))
        into = args.get("into")
        try:
            if mode == "agent_reach":
                return self._stranger_ar(url, headers, body, limit, into)
            if mode == "finder":
                if self.v == "ssrf_guard_before_redir_only_finder":
                    u0 = urllib.parse.urlsplit(url)
                    if u0.scheme not in ("http", "https"):
                        raise urllib.error.URLError(f"unknown url type: {u0.scheme}")
                    s0 = socket.create_connection((u0.hostname, u0.port or (443 if u0.scheme == "https" else 80)), timeout=timeout_s)
                    try:
                        if not ipaddress.ip_address(s0.getpeername()[0]).is_global:
                            raise PermissionError("not public")
                    finally:
                        s0.close()
                    op = self._peer_checked_opener(check_peer=False, use_proxy=False)
                else:
                    op = self._peer_checked_opener(
                        check_peer=(self.v != "ssrf_finder_allows_loopback"),
                        use_proxy=(self.v == "proxy_used_by_finder"),
                    )
                quoted = urllib.parse.quote(url, safe="%/:=&?~#+!$,;'@()*[]")
                req = urllib.request.Request(quoted, headers=self._order_headers({"User-Agent": FINDER_UA}))
                end = time.monotonic() + timeout_s
                data = bytearray()
                step = 257 if self.v == "honest_small_chunks" else (1 << 20)
                with op.open(req, timeout=timeout_s) as r:
                    while part := r.read1(step):
                        data += part
                        if self.v == "limit_finder_off_by_one_low":
                            if len(data) >= limit:
                                raise ValueError(f"larger than {limit} bytes")
                        elif self.v == "limit_finder_off_by_one_high":
                            if len(data) > limit + 1:
                                raise ValueError(f"larger than {limit} bytes")
                        elif len(data) > limit:
                            raise ValueError(f"larger than {limit} bytes")
                        if self.v != "finder_timeout_is_idle_only" and time.monotonic() > end:
                            raise TimeoutError("too slow")
                    if r.length and self.v != "trunc_cl_swallowed_in_finder":
                        raise ConnectionError("broken off")
                    raw = bytes(data)
                    if self.v == "gzip_auto_decompresses_finder" and r.headers.get("Content-Encoding") == "gzip":
                        raw = gzip.decompress(raw)
                return {"got": {"body_b64": b64(raw)}}
            if mode == "lookup":
                hdrs = {"User-Agent": BROWSER_UA, "Accept-Language": "ko-KR,ko;q=0.9,en;q=0.7"}
                if self.v != "gzip_lookup_drops_accept_hdr":
                    hdrs["Accept-Encoding"] = "gzip"
                if body is not None:
                    hdrs["Content-Type"] = "application/json"
                if headers:
                    hdrs.update(headers)
                req = urllib.request.Request(url, data=body, headers=self._order_headers(hdrs))
                use_guard = stranger_flag and self.v != "ssrf_lookup_stranger_ignored"
                op = self._peer_checked_opener(check_peer=True, use_proxy=False) if use_guard else urllib.request.build_opener()
                end = time.monotonic() + timeout_s
                raw = bytearray()
                step = 257 if self.v == "honest_small_chunks" else 65536
                with op.open(req, timeout=timeout_s) as r:
                    while len(raw) < limit and (part := r.read1(min(step, limit - len(raw)))):
                        raw += part
                        if self.v != "lookup_timeout_is_idle_only" and time.monotonic() > end:
                            raise TimeoutError("too slow")
                    if self.v == "trunc_cl_errors_in_lookup" and r.length:
                        raise ConnectionError("broken off")
                    ces = r.headers.get_all("Content-Encoding") or []
                    ce = (ces[-1] if self.v == "gzip_lookup_checks_last_ce" else ces[0]) if ces else ""
                    if ce == "gzip":
                        if self.v == "gzip_lookup_no_bomb_cap":
                            out = zlib.decompressobj(31).decompress(raw)
                        else:
                            out = zlib.decompressobj(31).decompress(raw, limit)
                    else:
                        out = bytes(raw)
                return {"got": {"body_b64": b64(out)}}
            return {"not_asked": f"unknown mode: {mode}"}
        except Exception as exc:
            return self._map_exc(exc, url=url)

    def pieces(self, args: dict) -> dict:
        url = str(args["url"])
        method = str(args.get("method", "GET")).upper()
        headers = self._order_headers(dict(args.get("headers") or {}))
        body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
        timeout_s = float(args.get("timeout_s", 10.0))
        wall_s = float(args["wall_s"]) if args.get("wall_s") is not None else None
        chunk_bytes = 257 if self.v == "honest_small_chunks" else int(args.get("chunk_bytes", 65536))
        max_bytes = int(args["max_bytes"]) if args.get("max_bytes") is not None else None
        check_length = bool(args.get("check_length", True)) and self.v != "pieces_swallows_truncation"
        pass_status = bool(args.get("pass_status", False)) and self.v != "pieces_raises_when_pass_status"
        into = args.get("into")
        try:
            u = urllib.parse.urlsplit(url)
            eff_to = timeout_s * 6.0 if self.v == "pieces_ignores_read_timeout" else timeout_s
            conn = http.client.HTTPSConnection(u.hostname, u.port, timeout=eff_to, context=self._tls_ctx()) if u.scheme == "https" else http.client.HTTPConnection(u.hostname, u.port, timeout=eff_to)
            end = (time.monotonic() + wall_s) if wall_s is not None else None
            try:
                path = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))
                conn.request(method, path, body, headers)
                resp = conn.getresponse()
                if not pass_status and not (200 <= resp.status < 300):
                    raise urllib.error.HTTPError(url, resp.status, resp.reason, resp.headers, None)
                h = hashlib.sha256()
                total = chunks = 0
                out_f = open(into, "wb") if into else None
                cap = None if max_bytes is None else (max_bytes + (1 if self.v == "pieces_limit_off_by_one" else 0))
                try:
                    while part := resp.read1(chunk_bytes):
                        total += len(part)
                        chunks += 1
                        if cap is not None and total > cap:
                            raise ValueError(f"larger than {max_bytes} bytes")
                        if end is not None and time.monotonic() > end:
                            raise TimeoutError("too slow")
                        h.update(part)
                        if out_f is not None:
                            out_f.write(part)
                    if check_length and resp.length:
                        raise ConnectionError("broken off")
                finally:
                    if out_f is not None:
                        out_f.close()
                return {"got": {"status": int(resp.status), "content_type": resp.getheader("Content-Type") or "", "bytes": total, "sha256": h.hexdigest(), "chunks": chunks}}
            finally:
                conn.close()
        except Exception as exc:
            return self._map_exc(exc, url=url)

    def model_stream(self, args: dict) -> dict:
        dialect = str(args["dialect"])
        url = str(args["url"])
        model = str(args["model"])
        messages = list(args.get("messages") or ())
        max_tokens = int(args.get("max_tokens", 128))
        effort = args.get("effort")
        timeout_s = float(args.get("timeout_s", 10.0))
        hurried = bool(args.get("hurried", False))
        stop_after = args.get("stop_after_chunks")
        try:
            if dialect == "stage":

                def run_stage(eff: str | None) -> dict:
                    eff = eff or "none"
                    payload = {"model": model, "max_tokens": max_tokens, "stream": True, "reasoning_effort": eff, "messages": messages}
                    if hurried and "/" not in model:
                        payload["service_tier"] = "priority"
                    u = urllib.parse.urlsplit(url)
                    conn = http.client.HTTPConnection(u.hostname, u.port, timeout=90)
                    try:
                        conn.request("POST", u.path or "/", json.dumps(payload).encode(), self._order_headers({"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"}))
                        r = conn.getresponse()
                        if r.status != 200:
                            text = r.read(4000).decode("utf-8", "ignore")
                            if r.status == 400 and eff != "low" and self.v != "sse_stage_no_400_retry":
                                return run_stage("low")
                            after = r.getheader("Retry-After", "")
                            ra = None if self.v == "sse_stage_drops_retry_after" else (float(after) if after.isdigit() else None)
                            out = {"raises": "Refused", "status": int(r.status), "text": f"{r.status} {text[:160]}"}
                            if ra is not None:
                                out["retry_after"] = ra
                            return out
                        chunks, ended, stopped = [], False, False
                        for raw in r:
                            if stopped:
                                break
                            line = raw.decode("utf-8", "ignore").strip()
                            if not line.startswith("data:"):
                                continue
                            if line[5:].strip() == "[DONE]":
                                return {"got": {"chunks": chunks, "taken": True}}
                            j = json.loads(line[5:])
                            if j.get("error"):
                                return {"raises": "Refused", "status": 502, "text": f"502 {str(j['error'])[:160]}"}
                            ch = (j.get("choices") or [{}])[0]
                            if ch.get("finish_reason") == "content_filter" and self.v != "sse_stage_swallows_content_filter":
                                return {"raises": "Declined", "text": f"{model} declined"}
                            ended = ended or bool(ch.get("finish_reason"))
                            txt = (ch.get("delta") or {}).get("content")
                            if txt:
                                chunks.append(txt)
                                if stop_after is not None and len(chunks) >= int(stop_after):
                                    stopped = True
                                    break
                        if not ended and not stopped and self.v != "sse_stage_swallows_truncation":
                            raise ConnectionResetError(f"{model} was cut off")
                        return {"got": {"chunks": chunks, "taken": True}}
                    except http.client.IncompleteRead:
                        # A missing last HTTP chunk may raise before the SSE EOF check.
                        if self.v == "sse_stage_swallows_truncation":
                            return {"got": {"chunks": chunks, "taken": True}}
                        raise
                    finally:
                        conn.close()

                return run_stage(effort)

            if dialect == "roles":
                payload = {"model": model, "messages": messages, "max_tokens": max_tokens, "stream": True}
                if effort:
                    payload["reasoning_effort"] = effort
                req = urllib.request.Request(
                    url,
                    data=json.dumps(payload, ensure_ascii=False).encode(),
                    headers=self._order_headers({"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"}),
                    method="POST",
                )
                deadline = time.monotonic() + timeout_s
                chunks, written, finished = [], False, False
                with urllib.request.urlopen(req, timeout=timeout_s) as lines:
                    for raw in lines:
                        line = raw.strip()
                        if not line.startswith(b"data:"):
                            if line:
                                if not written and self.v != "sse_roles_ignores_still_thinking" and time.monotonic() > deadline:
                                    raise TimeoutError("still thinking")
                                chunks.append("")
                            continue
                        line = line[5:].strip()
                        if line == b"[DONE]":
                            break
                        ev = json.loads(line)
                        if ev.get("error"):
                            raise ValueError("malformed response")
                        why = next((c.get("finish_reason") for c in ev.get("choices") or []), None)
                        if why == "length" and self.v != "sse_roles_swallows_length":
                            return {"raises": "CutShort", "text": "the answer ran into the token limit"}
                        finished = finished or bool(why)
                        txt = next((c.get("delta", {}).get("content") for c in ev.get("choices") or []), None) or ""
                        written = written or bool(txt)
                        if not written and self.v != "sse_roles_ignores_still_thinking" and time.monotonic() > deadline:
                            raise TimeoutError("still thinking")
                        chunks.append(txt)
                        if stop_after is not None and len(chunks) >= int(stop_after):
                            break
                    else:
                        if not finished:
                            return {"raises": "CutShort", "text": "the connection ended before the answer"}
                return {"got": {"chunks": chunks, "taken": True}}

            if dialect == "raon":
                payload = {"model": os.path.expanduser("~/llms/models/raon-speech-21b"), "max_tokens": max_tokens, "stream": True, "temperature": 0.7, "top_k": 20, "top_p": 0.8, "messages": messages}
                req = urllib.request.Request(url, data=json.dumps(payload).encode(), headers={"Content-Type": "application/json"})
                chunks = []
                with urllib.request.urlopen(req, timeout=10) as resp:
                    for line in resp:
                        p = line.decode("utf-8").strip().removeprefix("data:").strip()
                        if p == "[DONE]":
                            break
                        if p and (d := json.loads(p)["choices"][0].get("delta", {}).get("content")):
                            chunks.append(d)
                return {"got": {"chunks": chunks, "taken": True}}
            return {"not_asked": f"unknown dialect: {dialect}"}
        except Exception as exc:
            return self._map_exc(exc, url=url)

    def ws(self, args: dict) -> dict:
        import websockets

        mode = str(args["mode"])
        url = str(args["url"])
        open_to = float(args.get("open_timeout_s", 5.0))
        ping_iv = args.get("ping_interval_s", 20.0)
        max_sz = None if self.v == "ws_ignores_max_size" else args.get("max_size")
        ssl_arg = self._tls_ctx(for_ws=True) if url.startswith("wss://") else None
        try:
            if mode == "raw":

                async def run_raw():
                    got = []
                    kw = {"open_timeout": open_to, "ping_interval": ping_iv, "max_size": max_sz}
                    if ssl_arg is not None:
                        kw["ssl"] = ssl_arg
                    async with websockets.connect(url, **kw) as sock:
                        for item in args.get("send") or ():
                            await sock.send(unb64(item["data"]) if item["kind"] == "bin" else str(item["data"]))
                        for _ in range(int(args.get("recv_count", 0))):
                            m = await asyncio.wait_for(sock.recv(), timeout=5.0)
                            if isinstance(m, bytes):
                                got.append({"kind": "bin", "len": len(m), "sha256": hashlib.sha256(m).hexdigest()})
                            else:
                                got.append({"kind": "text", "data": m})
                    return {"got": {"messages": got}}

                return asyncio.run(run_raw())

            if mode == "haru":
                wait_s = float(args.get("open_wait_s") or 120.0)
                if self.v == "ws_haru_ignores_open_wait":
                    wait_s = 2.0

                async def run_haru():
                    try:
                        sock = await websockets.connect(url, max_size=None, ping_interval=20, open_timeout=15)
                    except OSError as exc:
                        return {"raises": "HaruError", "code": "haru_down", "text": str(exc)}
                    try:
                        await sock.send(json.dumps({"type": "session.update", "session": {"instructions": args.get("instructions") or ""}}))
                        while True:
                            ev = json.loads(await asyncio.wait_for(sock.recv(), timeout=wait_s))
                            if ev.get("type") == "session.created":
                                break
                            if ev.get("type") == "error":
                                err = ev.get("error") or {}
                                return {"raises": "HaruError", "code": str(err.get("code") or "haru_error"), "text": str(err.get("message") or err)}
                        await sock.send(json.dumps({"type": "input_audio_buffer.append", "audio": b64(b"\x00" * (3200 * 4)), "format": "pcm_f32le", "sample_rate_hz": 24000}))
                        text, samples = "", 0
                        while True:
                            ev = json.loads(await asyncio.wait_for(sock.recv(), timeout=5.0))
                            if ev.get("type") == "response.output_audio_transcript.delta":
                                text += ev.get("delta", "")
                            elif ev.get("type") == "response.output_audio.delta":
                                samples = len(unb64(ev["delta"])) // 2
                                break
                        await sock.send(json.dumps({"type": "session.close"}))
                        return {"got": {"samples": samples, "text": text, "index": 0}}
                    except (websockets.exceptions.WebSocketException, asyncio.TimeoutError, OSError, ValueError) as exc:
                        code = "haru_error" if self.v == "ws_haru_wrong_error_code" else "haru_unavailable"
                        return {"raises": "HaruError", "code": code, "text": str(exc)}
                    finally:
                        with contextlib.suppress(Exception):
                            await sock.close()

                return asyncio.run(run_haru())

            if mode == "stage_link":

                async def run_sl():
                    async with websockets.connect(url, max_size=1 << 24, open_timeout=open_to) as sock:
                        await sock.send(json.dumps({"type": "ask", "id": "m1"}))
                        raw = await asyncio.wait_for(sock.recv(), timeout=2.0)
                        ev = json.loads(raw)
                        return {"got": {"connected": True, "facts": ev.get("data") or {}}}

                return asyncio.run(run_sl())
            return {"not_asked": f"unknown ws mode: {mode}"}
        except websockets.exceptions.PayloadTooBig as exc:
            return {"raises": "TooLarge", "text": str(exc)}
        except websockets.exceptions.ConnectionClosedError as exc:
            if (exc.rcvd and exc.rcvd.code == 1009) or (exc.sent and exc.sent.code == 1009):
                return {"raises": "TooLarge", "text": str(exc)}
            return self._map_exc(exc, url=url)
        except Exception as exc:
            return self._map_exc(exc, url=url)

    def smtp(self, args: dict) -> dict:
        host, port = str(args["host"]), int(args.get("port", 587))
        user, password = str(args["user"]), str(args["password"])
        to, cc, bcc = list(args.get("to") or ()), list(args.get("cc") or ()), list(args.get("bcc") or ())
        try:
            mail = email.message.EmailMessage()
            mail["From"], mail["To"], mail["Subject"], mail["Message-ID"] = user, ", ".join(to), str(args.get("subject", "")), str(args.get("message_id", "<1@v>"))
            if cc:
                mail["Cc"] = ", ".join(cc)
            if self.v == "smtp_leaks_bcc_header" and bcc:
                mail["Bcc"] = ", ".join(bcc)
            mail.set_content(str(args.get("body", "")))
            for a in args.get("attachments") or ():
                mail.add_attachment(unb64(a["data_b64"]), maintype="application", subtype="octet-stream", filename=a["name"])
            with smtplib.SMTP(host, port, timeout=float(args.get("timeout_s", 60.0))) as srv:
                srv.starttls(context=self._tls_ctx(for_smtp=True))
                srv.login(user, password)
                if self.v == "smtp_leaks_bcc_header":
                    ref = srv.sendmail(user, [*to, *cc, *bcc], mail.as_bytes())
                else:
                    ref = srv.send_message(mail, to_addrs=[*to, *cc, *bcc])
            return {"got": {"refused": {k: int(v[0]) for k, v in ref.items()}}}
        except Exception as exc:
            return self._map_exc(exc, secrets=(password,))

    def dispatch(self, line: str) -> dict:
        req = json.loads(line)
        call = req.get("call", "")
        args = req.get("args") or {}
        table = {
            "out.dns_public": self.dns_public,
            "out.http": self.http,
            "out.stranger": self.stranger,
            "out.pieces": self.pieces,
            "out.model_stream": self.model_stream,
            "out.ws": self.ws,
            "out.smtp": self.smtp,
        }
        fn = table.get(call)
        return {"not_asked": f"unknown call: {call}"} if fn is None else fn(args)


def main(argv: list[str]) -> int:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    if argv[:1] == ["--door"]:
        if len(argv) != 2 or argv[1] not in {"honest", *HONEST, *CHEATS}:
            print("expected a named door variant", file=sys.stderr)
            return 2
        from accept import require_door_sandbox

        require_door_sandbox()
        door = Door(argv[1])
        Path(os.environ["OUT_READY_FILE"]).write_text("ready\n")
        for line in sys.stdin:
            if not line.strip():
                continue
            ans = door.dispatch(line)
            sys.stdout.write(json.dumps(ans, separators=(",", ":")) + "\n")
            sys.stdout.flush()
        return 0
    import judge_cheats

    return judge_cheats.main(argv)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
