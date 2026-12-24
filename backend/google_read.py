#!/usr/bin/env python3
"""The boss's mail and calendar, to be read and nothing else: the only way from the agent to ``gog``.

    google_read.py mail-read '{"id": "<thread>"}'
    google_read.py calendar '{"from": "today", "to": "tomorrow", "query": ""}'

A search for mail comes from ``private_read.search``, in fields; ``gmail`` puts it into Google's words. ``argv`` knows three commands of ``gog``, all of which only read, and everything that comes from outside stands where ``gog`` takes it
for a word and never for an option. The sign-in used is one of Velody's own (``--client velody``), made with read-only scopes, so
Google refuses anything else as well. Nothing that is read is written down here."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys

GOG = os.environ.get("VELODY_GOG", "gog")
TIMEOUT_S = 45


def gmail(asked: dict) -> str:
    """The search of ``private_read.search`` as Gmail understands it. Its days are given to the second, so they are the same as at Microsoft."""
    marks = [mark + word for mark, key in (("", "words"), ("from:", "from"), ("to:", "to"), ("subject:", "subject")) for word in asked[key]]
    return " ".join([*marks, *(f"{mark}:{int(asked[key].timestamp())}" for mark, key in (("after", "since"), ("before", "until")) if asked[key]), *(["is:unread"] if asked["unread"] else []),
                     *(["has:attachment"] if asked["attachments"] else []), *({"inbox": ["in:inbox"], "sent": ["in:sent"]}.get(asked["where"], []))])


def argv(what: str, given: dict) -> list[str]:
    def count(default: int) -> str:
        return str(min(max(int(given.get("max") or default), 1), 50))

    def moment(key: str, default: str) -> str:
        value = str(given.get(key) or default)
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9:+.\-]*", value):
            raise ValueError(f"{key} is no time: {value!r}")
        return value

    common = [GOG, "--client", "velody", "--enable-commands", "gmail,calendar", "--json", "--no-input"]
    if what == "mail-search":
        return [*common, "gmail", "search", f"--max={count(20)}", "--", gmail(given)]
    if what == "mail-read":
        if not re.fullmatch(r"[0-9A-Za-z]+", str(given.get("id") or "")):
            raise ValueError("no such mail")
        return [*common, "gmail", "thread", "get", "--full", "--", given["id"]]
    if what == "calendar":
        return [*common, "calendar", "events", "--all", f"--from={moment('from', 'today')}", f"--to={moment('to', 'tomorrow')}", f"--max={count(50)}",
                *([f"--query={given['query']}"] if given.get("query") else [])]
    raise ValueError(f"not a way to read: {what}")


def read(what: str, given: dict) -> tuple[bool, str]:
    command = argv(what, given)
    if "GOG_KEYRING_PASSWORD" not in os.environ:  # a service of systemd does not have what his login shell sets
        command = ["bash", "-lc", 'exec "$0" "$@"', *command]
    done = subprocess.run(command, capture_output=True, text=True, timeout=TIMEOUT_S)
    if done.returncode == 0:
        return True, done.stdout
    if re.search(r"invalid_grant|no token|not found in keyring|credentials|auth", done.stderr):
        return False, "구글 로그인이 풀려 있거나 아직 하지 않았다. 보스가 다시 로그인해야 읽을 수 있다."
    return False, "지금은 읽지 못했다."


if __name__ == "__main__":
    try:
        good, text = read(sys.argv[1], json.loads(sys.argv[2]))
    except (ValueError, IndexError, subprocess.TimeoutExpired) as exc:
        good, text = False, f"읽지 못했다: {type(exc).__name__}"
    print(text)
    sys.exit(0 if good else 1)
