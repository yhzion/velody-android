#!/usr/bin/env python3
"""Black-box judge of the queue store through store-drive.

    QUEUE_BIN=<velody-queue> STORE_DRIVE=<store-drive> python3 store.py [row name ...]

Each row uses a fresh folder and prints one PASS or FAIL line. Standard library only.
"""

import atexit
import concurrent.futures
import hashlib
import json
import os
import random
import re
import runpy
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from contextlib import closing
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOC = HERE.parents[3] / "docs" / "job-queue.md"
check_matrix = runpy.run_path(str(HERE / "helpers" / "matrix.py"))["check_matrix"]  # The judge runs under python -I.
MATRIX = json.load(open(HERE / "store_matrix.json"))
CELLS = {(c["state"], c["event"]): c for c in MATRIX["cells"]}
BRANCHES = json.load(open(HERE / "store_branches.json"))
BYPATH, DEFAULT = BRANCHES["paths"], {}
for _e in BRANCHES["entries"]:
    if _e.get("default"):
        DEFAULT[tuple(_e["cell"].split(" × "))] = _e
ACTIVE, TERMINAL = MATRIX["states"]["active"], MATRIX["states"]["terminal"]
BY = MATRIX["events"]
ALL_EVENTS = BY["gateway"] + BY["scheduler"] + BY["recovery"]
STATES = ACTIVE + TERMINAL
BOOT = open("/proc/sys/kernel/random/boot_id").read().strip()
HASH = "ab" * 32
ORDER = {
    "kind": "podcast",
    "request": {"since": "2026-12-21", "until": "2026-12-27", "about": "gardening", "label": "this week"},
    "title": "Garden podcast",
    "device": "demo-phone",
    "gpu": 0,
    "match_key": "podcast",
    "replaces": [],
}
RESULT = {"id": "velody-pod-" + "0" * 32, "title": "Garden podcast", "artist": "made up", "duration_ms": 12345, "topics": ["gardening"]}
EXIT = {
    "exit_ok": {"result": "success", "code": "exited", "status": "0"},
    "exit_retryable": {"result": "exit-code", "code": "exited", "status": "75"},
    "exit_fatal": {"result": "exit-code", "code": "exited", "status": "1"},
}
CODES = {"exit_retryable": "voices_failed", "exit_fatal": "writer_failed", "attempt_lost": "lost"}
PROPOSAL = [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]
SETTLE = {"never_ran", "exit_ok", "exit_proposal", "exit_retryable", "exit_fatal", "attempt_lost", "effect_unknown", "stop_confirmed"}
NOARGS = {"retry_due", "approval_deadline", "age_deadline", "uncertain_deadline", "stop_overdue", "stop_sent", "cancel", "user_retry"}
TEXT = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$")
EVIDENCE_COLS = ("claim", "exit_result", "exit_code", "exit_status", "result", "receipt", "launched_at", "recorded_at")
CHANGING = {
    "state",
    "version",
    "ended_at",
    "told_at",
    "retry_at",
    "replaced_by",
    "age_deadline",
    "approval_deadline",
    "uncertain_deadline",
    "cancel_at",
    "stop_sent_at",
    "stop_escalated_at",
    "never_ran",
    "current_attempt",
    "last_code",
    "result",
}
TIMERS = ("retry_at", "approval_deadline", "uncertain_deadline", "age_deadline")
_Count = [0]


class Fail(Exception):
    pass


def ok(cond, msg):
    if not cond:
        raise Fail(msg)


def stamp(t=None):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t or time.time()))


def parse_stamp(s):
    return time.mktime(time.strptime(s, "%Y-%m-%dT%H:%M:%SZ")) - time.timezone if isinstance(s, str) and TEXT.match(s) else None


def drive_argv(folder):
    return shlex.split(os.environ["STORE_DRIVE"]) + [folder]


_ROOM = tempfile.mkdtemp(prefix="store-run-")  # every folder of this run; gone when it ends
atexit.register(shutil.rmtree, _ROOM, ignore_errors=True)


def scratch(tag):
    d = tempfile.mkdtemp(prefix=f"store-{tag}-", dir=_ROOM)
    os.makedirs(os.path.join(d, "data"), exist_ok=True)
    return d


class Drive:
    """One store-drive on one folder: the first line answers the open, then one line per command."""

    def __init__(self, folder, log_path=None):
        self.folder, self.lines, self.pos = folder, [], 0
        self.lock, self.changed = threading.Lock(), threading.Event()
        self.log = open(log_path or os.path.join(os.path.dirname(folder.rstrip("/")) or folder, "drive.log"), "wb")
        self.proc = subprocess.Popen(drive_argv(folder), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, text=True, bufsize=1)
        threading.Thread(target=self._read, daemon=True).start()
        self.opened = self.next_line(30)
        ok(isinstance(self.opened, dict) and self.opened.get("opened") == "ready", f"expected the first line to say opened ready, got {self.opened}; log: {self.tail()}")

    def _read(self):
        for line in self.proc.stdout:
            with self.lock:
                self.lines.append(line)
            self.changed.set()

    def tail(self):
        self.log.flush()
        try:
            return open(self.log.name, errors="replace").read()[-400:] or "(empty log)"
        except OSError:
            return "(no log)"

    def next_line(self, timeout):
        end = time.monotonic() + timeout
        while self.pos >= len(self.lines):
            if self.proc.poll() is not None and self.pos >= len(self.lines):
                ok(False, f"store-drive ended (code {self.proc.returncode}) before answering; log: {self.tail()}")
            if time.monotonic() > end:
                ok(False, f"no answer within {timeout:.0f}s; log: {self.tail()}")
            self.changed.wait(0.05)
        with self.lock:
            line = self.lines[self.pos]
        self.pos += 1
        try:
            return json.loads(line)
        except ValueError:
            ok(False, f"store-drive printed a line that is not JSON: {line[:200]!r}")

    def cmd(self, timeout=60, **obj):
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()
        return self.next_line(timeout)

    def close(self):
        rc = None
        try:
            self.proc.stdin.close()
            rc = self.proc.wait(timeout=20)
        except Exception:
            pass
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self.log.close()
        return rc


class Reader:
    """The harness's own read of the database file."""

    def __init__(self, folder):
        self.con = sqlite3.connect(os.path.join(folder, "queue.db"), timeout=10, isolation_level=None)
        self.con.row_factory = sqlite3.Row

    def rows(self, sql, args=()):
        return [dict(r) for r in self.con.execute(sql, args).fetchall()]

    def one(self, sql, args=()):
        r = self.con.execute(sql, args).fetchone()
        return dict(r) if r else None

    def value(self, sql, args=()):
        r = self.con.execute(sql, args).fetchone()
        return r[0] if r else None

    def snap(self, jid):
        job = self.one("SELECT * FROM jobs WHERE id=?", (jid,))
        ok(job, f"job {jid} is not in the file")
        return {
            "job": job,
            "attempts": self.rows("SELECT * FROM attempts WHERE job=? ORDER BY n", (jid,)),
            "effects": self.rows("SELECT * FROM effects WHERE job=? ORDER BY n", (jid,)),
            "slots": self.rows("SELECT * FROM slots WHERE job=? ORDER BY resource", (jid,)),
            "news": self.rows("SELECT * FROM news WHERE job=? ORDER BY seq", (jid,)),
            "counters": self.counters(),
            "totals": {"jobs": self.value("SELECT count(*) FROM jobs"), "news": self.value("SELECT count(*) FROM news"), "keys": self.value("SELECT count(*) FROM order_keys")},
        }

    def counters(self):
        return {
            "latest_seq": self.value("SELECT seq FROM sqlite_sequence WHERE name='news'") or 0,
            "order_no": int(self.value("SELECT value FROM meta WHERE key='order_no'") or 0),
            "gap_seq": int(self.value("SELECT value FROM meta WHERE key='gap_seq'") or 0),
            "unfinished": self.value(f"SELECT count(*) FROM jobs WHERE state IN ({','.join('?' * len(ACTIVE))})", ACTIVE),
        }

    def xview(self, s):
        return {k: s[k] for k in ("job", "attempts", "effects", "slots", "news")}

    def close(self):
        self.con.close()


def diff(a, b, where=""):
    """What changed between two snapshots or dicts, as short text."""
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if a.get(k) != b.get(k):
                out.append(f"{where}{k}: {a.get(k)!r} -> {b.get(k)!r}"[:300])
    elif a != b:
        out.append(f"{where}{a!r} -> {b!r}"[:300])
    return "; ".join(out)


def xdiff(a, b):
    return "; ".join(d for d in (diff(a[k], b[k], k + ".") for k in ("job", "attempts", "effects", "slots", "news")) if d)


def new_order(tag, match, replaces=(), title="Garden podcast", **more):
    return dict(ORDER, match_key=match, replaces=list(replaces), title=title, request=dict(ORDER["request"], label=tag), **more)


def admit(drive, tag, key=None, **more):
    return drive.cmd(cmd="admit", key=key or f"k-{tag}", order=dict(new_order(tag, f"m-{tag}"), **more))


def canon(v):
    """A value of the file as the door should show it: JSON text parsed, 0 and 1 as booleans stay comparable."""
    if isinstance(v, str) and v[:1] in "[{":
        try:
            return json.loads(v)
        except ValueError:
            return v
    return v


# ---- the arguments of every event, built here and nowhere else ----
def default_args(event, snap):
    job, n = snap["job"], snap["job"]["current_attempt"] or 1
    effects = snap["effects"]
    by_state = lambda s: [e for e in effects if e["state"] == s]
    if event == "start":
        return {"resource": "cpu1" if by_state("approved") or by_state("dispatched") else f"gpu{job['gpu']}"}
    if event in NOARGS:
        return {}
    if event in ("launch_ok", "launch_unconfirmed", "never_ran", "stop_confirmed"):
        return {"attempt": n}
    if event == "approve":
        e = by_state("proposed")[0] if by_state("proposed") else {"n": 1, "payload_hash": "00" * 32}
        return {"effect": e["n"], "payload_hash": e["payload_hash"], "payload": True}
    if event == "decline":
        return {"effect": by_state("proposed")[0]["n"] if by_state("proposed") else 1}
    if event.startswith("resolve_"):
        return {"effect": by_state("unknown")[0]["n"] if by_state("unknown") else 1}
    if event == "told":
        return {"state": job["state"]}
    if event == "exit_ok":
        return {"attempt": n, "result": RESULT}
    if event == "exit_proposal":
        return {"attempt": n, "effects": PROPOSAL}
    if event in ("exit_retryable", "exit_fatal"):
        return {"attempt": n, "code": CODES[event], "exit": EXIT[event]}
    if event == "attempt_lost":
        return {"attempt": n, "code": "lost"}
    if event == "effect_unknown":
        return {"attempt": n, "effect": by_state("dispatched")[0]["n"] if by_state("dispatched") else 1}
    raise Fail(f"no arguments known for {event}")


def evidence_args(event, snap):
    """Section 2: late evidence on the named attempt: the exit record, the ordinary result, and a receipt of the attempt's effect."""
    job, atts = snap["job"], snap["attempts"]
    n = job["current_attempt"] or (atts[-1]["n"] if atts else 1)
    att = next((a for a in atts if a["n"] == n), None)
    args = {"attempt": n}
    if event != "launch_ok":
        args.update(exit=dict(EXIT["exit_ok"]), result=dict(RESULT))
        if att and att["effect_n"] is not None:
            args["receipt"] = {"n": att["effect_n"], "state": "applied", "source": "receiver"}
    return args


def fresh_order(kind, tag, match):
    """The default order; 'full': one with everything different from the default, to prove a user retry takes it all along;
    'listed': one whose replaces names a key."""
    if kind == "full":
        o = new_order(tag, match, [match + "-gone"], "Later podcast", device="demo-tablet", kind="later", gpu=1)
        return dict(o, request={"label": tag, "about": "cooking", "until": "2026-12-20"})
    if kind == "listed":
        return new_order(tag, match, [match + "-listed"])
    return new_order(tag, match)


def fresh_job(drive, reader, order=None, **more):
    _Count[0] += 1
    tag, key, match = f"c{_Count[0]}", f"k-c{_Count[0]}", f"m-c{_Count[0]}"
    order = dict(fresh_order(order, tag, match), **more)
    a = drive.cmd(cmd="admit", key=key, order=order)
    ok(a.get("ok") and a.get("id") and a.get("merged") is False, f"admission failed: {a}")
    check_fresh_job(reader, a["id"], order, "admission", key=key)
    return {"id": a["id"], "key": key, "match": match, "tag": tag, "order": order, "rival": None, "filler": None, "retry": None, "second": None}


def check_fresh_job(reader, jid, order, where, retry_of=None, key=None):
    """A new row of jobs as sections 1 and 10 say it: everything of the order, the last place, one hour of age, nothing else set."""
    j = reader.one("SELECT * FROM jobs WHERE id=?", (jid,))
    if key is not None:
        k = reader.one("SELECT * FROM order_keys WHERE key=?", (key,))
        ok(
            k and k["job"] == jid and re.fullmatch(r"[0-9a-f]{64}", k["body_hash"] or "") is not None and TEXT.match(k["at"] or "") is not None,
            f"{where}: the order key should name the job, a SHA-256 and the time: {k}",
        )
    strict = 0 if order["kind"] == "podcast" else 1
    ok(re.fullmatch(r"q-[0-9a-f]{32}", jid or "") is not None, f"{where}: the id should be q- and 32 hex, got {jid!r}")
    ok(j["kind"] == order["kind"] and truthy(j["strict"]) == bool(strict), f"{where}: kind and strict of the order: {j['kind']} {j['strict']}")
    ok(j["result_state"] == ("ordinary" if not strict else "strict"), f"{where}: result_state of the rule (8.1): {j['result_state']!r}")
    ok(
        canon(j["request"]) == order["request"] and j["title"] == order["title"] and j["device"] == order["device"],
        f"{where}: parameters, title and device of the order: {j['request']!r} {j['title']!r} {j['device']!r}",
    )
    ok(
        j["gpu"] == order.get("gpu") and j["match_key"] == order["match_key"] and canon(j["replaces"]) == list(order.get("replaces", [])),
        f"{where}: gpu, match key and replaces of the order: {j['gpu']} {j['match_key']} {j['replaces']!r}",
    )
    ok(
        j["state"] == "queued"
        and j["version"] == 1
        and j["revision"] == 1
        and j["restored"] == 0
        and j["never_ran"] == 0
        and j["current_attempt"] == 0
        and j["retry_of"] == retry_of
        and j["restore_question"] == 0,
        f"{where}: a new job: queued, version 1, revision 1, nothing restored or counted, retry_of {retry_of!r}: "
        f"{j['state']} v{j['version']} r{j['revision']} restored {j['restored']} never_ran {j['never_ran']} attempt {j['current_attempt']} retry_of {j['retry_of']!r}",
    )
    for col in ("approval_deadline", "uncertain_deadline", "retry_at", "cancel_at", "stop_sent_at", "stop_escalated_at", "ended_at", "told_at", "replaced_by", "resolved", "last_code", "result"):
        ok(j[col] is None, f"{where}: {col} of a new job should be empty, got {j[col]!r}")
    check_timer(j["age_deadline"], 3600, (time.time(),), where, "age_deadline of a new job")
    ok(abs(parse_stamp(j["admitted_at"]) - time.time()) <= 5, f"{where}: admitted_at should be now, got {j['admitted_at']!r}")
    ok(
        j["seq"] == reader.value("SELECT max(seq) FROM jobs") and j["order_no"] == reader.counters()["order_no"],
        f"{where}: the new job should take the last place: seq {j['seq']} order_no {j['order_no']}",
    )
    s = reader.snap(jid)
    ok(
        s["attempts"] == []
        and s["effects"] == []
        and s["slots"] == []
        and len(s["news"]) == 1
        and s["news"][0]["state"] == "queued"
        and s["news"][0]["told"] == 0
        and canon(s["news"][0]["applied"]) == [],
        f"{where}: a new job should have one queued news row and nothing else",
    )


def move_back(reader, jid, timers):
    """A deadline the event sets anew ("fresh age", "new deadline", "due now") can be told from the old one only
    when the old value was moved back in the file first."""
    for col in timers:
        reader.con.execute(f"UPDATE jobs SET {col}=? WHERE id=?", (stamp(time.time() + 60), jid))


def run_steps(drive, reader, ctx, steps, label):
    """The way to a branch: events on the job, admissions beside it, or a fixture written by the harness."""
    for st in steps:
        if isinstance(st, str):
            st = {"event": st}
        if "event" in st:
            snap = reader.snap(ctx["id"])
            state, args = snap["job"]["state"], dict(default_args(st["event"], snap), **st.get("args", {}))
            r = drive.cmd(cmd="apply", id=ctx["id"], v=snap["job"]["version"], event=st["event"], args=args)
            cell = CELLS[(state, st["event"])]
            moved = cell["kind"] == "move" or (cell["kind"] == "depends" and bool(cell["next"]))
            ok(r.get("ok") and (r.get("state") in cell["next"] if moved else r.get("state") == state), f"{label}: the way failed at {state} x {st['event']}: {r}")
            if st["event"] == "user_retry" and ctx["retry"] is None:
                ctx["retry"] = r.get("id")
        elif "admit" in st:
            kind = st["admit"]
            if kind == "replace":
                key, order = ctx["key"] + "-way", new_order(ctx["tag"] + "-way", ctx["match"] + "-way", [ctx["match"]], "Later podcast")
            elif kind == "merge":
                key, order = ctx["key"] + "-waym", dict(ctx["order"], title="Merged title", request=dict(ctx["order"]["request"], label="merged"), device="demo-tablet")
            elif kind == "listed":
                key, order = ctx["key"] + "-listed", new_order(ctx["tag"] + "-listed", ctx["match"] + "-listed", (), "Listed podcast", kind="later", gpu=1)
            else:
                key, order = ctx["key"] + "-" + kind, new_order(ctx["tag"] + "-" + kind, ctx["match"] if kind == "rival" else ctx["match"] + "-" + kind, (), "Rival podcast")
            a = drive.cmd(cmd="admit", key=key, order=order)
            ok(a.get("ok") and a.get("id"), f"{label}: the admission {kind} failed: {a}")
            if kind == "merge":
                ok(a.get("merged") is True and a["id"] == ctx["id"], f"{label}: the order should merge into this job: {a}")
                continue
            ok(a.get("merged") is False, f"{label}: the admission {kind} made no new job: {a}")
            check_fresh_job(reader, a["id"], order, label, key=key)
            ctx["rival"] = a["id"]
            if kind == "listed":
                s = drive.cmd(cmd="apply", id=a["id"], v=1, event="start", args={"resource": "gpu1"})
                ok(s.get("ok"), f"{label}: the listed job did not start: {s}")
            if kind == "second":
                ctx["second"] = a["id"]
            if kind == "filler":
                s = drive.cmd(cmd="apply", id=a["id"], v=1, event="start", args={"resource": "gpu0"})
                ok(s.get("ok"), f"{label}: the filler did not start: {s}")
                ctx["filler"] = a["id"]
        elif "sql" in st:
            for sql in st["sql"]:
                reader.con.execute(sql, (ctx["id"],))
    return ctx


def raise_event(drive, reader, jid, event, args):
    before = reader.snap(jid)
    t0 = time.time()
    answer = drive.cmd(cmd="apply", id=jid, v=before["job"]["version"], event=event, args=args)
    after = reader.snap(jid)
    return answer, before, after, (t0, time.time())


def check_pre(snap, pre, where):
    """What the way must have produced, read from the file before the event."""
    for k, v in (pre or {}).items():
        if k == "possibly_sent":
            ok(possibly_sent(snap) == v, f"{where}: the way should leave the effect {'possibly' if v else 'not possibly'} sent")
        elif k == "counted":
            ok(sum(1 for a in snap["attempts"] if a["outcome"] != "never_ran") == v, f"{where}: expected {v} counted attempts")
        elif k == "effect_state":
            ok({e["n"]: e["state"] for e in snap["effects"]} == {int(n): s for n, s in v.items()}, f"{where}: effects {snap['effects']} not {v}")


def possibly_sent(snap):
    """Section 7: an effect may have been sent if one of its attempts ended other than never_ran, without a
    local no-send receipt, and no receiver receipt on it or a later attempt of the effect settles that."""
    for e in snap["effects"]:
        if e["resolved"]:
            continue
        atts = [a for a in snap["attempts"] if a["effect_n"] == e["n"]]
        for a in atts:
            if a["outcome"] in (None, "never_ran"):
                continue
            r = json.loads(a["receipt"]) if a["receipt"] else {}
            if r.get("source") == "local" and r.get("state") == "not_applied":
                continue
            later = [json.loads(b["receipt"]) for b in atts if b["n"] >= a["n"] and b["receipt"]]
            if any(x.get("source") == "receiver" for x in later):
                continue
            return True
    return False


def check_timer(value, distance, nows, where, col):
    t = parse_stamp(value)
    ok(t is not None, f"{where}: expected {col} set as UTC text, got {value!r}")
    got = min(abs(t - n - distance) for n in nows)
    ok(got <= 2, f"{where}: expected {col} about {distance} s from now, got {t - nows[0]:+.0f} s")


def same_news_applied(after, where):
    """Section 7: news names the numbers already applied."""
    if after["news"]:
        want = sorted(e["n"] for e in after["effects"] if e["state"] == "applied")
        got = after["news"][-1]["applied"]
        ok(got == json.dumps(want) or got == json.dumps(want, separators=(",", ":")) or canon(got) == want, f"{where}: the last news row should name the applied effects {want}, got {got!r}")


def check_move(answer, before, after, event, args, want, set_, where, ctx, nows):
    bj, aj, jid = before["job"], after["job"], before["job"]["id"]
    ok(answer.get("state") == want and answer.get("version") == bj["version"] + 1, f"{where}: expected the answer {want} at version {bj['version'] + 1}, got {answer}")
    ok(aj["state"] == want and aj["version"] == bj["version"] + 1, f"{where}: expected the file to hold {want} at version {bj['version'] + 1}, got {aj['state']} {aj['version']}")
    timers = set_.get("timers", {})
    for col in TIMERS:
        if col in timers:
            check_timer(aj[col], timers[col], nows, where, col)
        elif col == "age_deadline":
            # 6.1: the hour ends with the first attempt that counts; one that never ran leaves it
            if event in SETTLE and event != "never_ran":
                ok(aj[col] is None, f"{where}: an attempt that counts should clear age_deadline, got {aj[col]!r}")
            else:
                ok(aj[col] == bj[col], f"{where}: age_deadline changed: {bj[col]!r} -> {aj[col]!r}")
        else:
            ok(aj[col] is None, f"{where}: expected {col} cleared on {want}, got {aj[col]!r}")
    for col in set_.get("clear", []):
        ok(aj[col] is None, f"{where}: expected {col} cleared, got {aj[col]!r}")
    if want in TERMINAL:
        ok(TEXT.match(aj["ended_at"] or "") is not None, f"{where}: expected ended_at set on a terminal job, got {aj['ended_at']!r}")
    else:
        ok(aj["ended_at"] == bj["ended_at"], f"{where}: ended_at changed on a job that did not end")
    if want == "replaced":
        ok(TEXT.match(aj["told_at"] or "") is not None and aj["replaced_by"], f"{where}: expected told_at and replaced_by on a replaced job")
        if set_.get("replaced_by") == "rival":
            ok(aj["replaced_by"] == ctx["rival"], f"{where}: expected replaced_by the waiting rival {ctx['rival']}, got {aj['replaced_by']}")
    else:
        ok(aj["told_at"] == bj["told_at"] and aj["replaced_by"] == bj["replaced_by"], f"{where}: told_at or replaced_by changed on a job that was not replaced")
    for col in CELLS[(bj["state"], event)]["clears"]:
        ok(aj[col] is None, f"{where}: expected {col} cleared by the cell, got {aj[col]!r}")
    for col in (c for c in bj if c not in CHANGING):
        ok(aj[col] == bj[col], f"{where}: column {col} changed: {bj[col]!r} -> {aj[col]!r}")
    # columns that only one event may change
    if event == "cancel":
        ok(TEXT.match(aj["cancel_at"] or "") is not None, f"{where}: expected cancel_at set by a cancel, got {aj['cancel_at']!r}")
    else:
        ok(aj["cancel_at"] == bj["cancel_at"], f"{where}: cancel_at changed by {event}: {bj['cancel_at']!r} -> {aj['cancel_at']!r}")
    if "last_code" in set_:
        ok(aj["last_code"] == set_["last_code"], f"{where}: last_code {bj['last_code']!r} -> {aj['last_code']!r}, expected {set_['last_code']!r}")
    elif want != "replaced":  # a job that ends replaced may or may not carry the code of its last outcome
        ok(aj["last_code"] == bj["last_code"], f"{where}: last_code changed by {event}: {bj['last_code']!r} -> {aj['last_code']!r}")
    work = not any(a["effect_n"] is not None for a in before["attempts"] if a["n"] == bj["current_attempt"])
    if event == "exit_ok" and want == "succeeded" and work:  # the ordinary work result reaches the job; an effect attempt has none
        ok(canon(aj["result"]) == args.get("result"), f"{where}: expected the ordinary result on the job, got {aj['result']!r}")
    else:
        ok(aj["result"] == bj["result"], f"{where}: jobs.result changed by {event}: {bj['result']!r} -> {aj['result']!r}")
    for col in ("stop_sent_at", "stop_escalated_at"):
        ok(aj[col] == bj[col] or col in CELLS[(bj["state"], event)]["clears"], f"{where}: {col} changed by {event}")
    if event in SETTLE:
        expected = bj["never_ran"] + (1 if event == "never_ran" else 0)
        ok(aj["never_ran"] == expected, f"{where}: never_ran {bj['never_ran']} -> {aj['never_ran']}, expected {expected}")
    if "never_ran" in set_:
        ok(aj["never_ran"] == set_["never_ran"], f"{where}: expected never_ran {set_['never_ran']}, got {aj['never_ran']}")
    grown = after["news"][len(before["news"]) :]
    ok(after["news"][: len(before["news"])] == before["news"] and len(grown) == 1, f"{where}: expected exactly one news row for the move, got {len(grown)}")
    ok(
        grown and grown[0]["state"] == want and grown[0]["told"] == set_.get("news_told", 1 if want == "replaced" else 0) and TEXT.match(grown[0]["at"] or "") is not None,
        f"{where}: expected a news row of {want}, got {grown[:1]}",
    )
    same_news_applied(after, where)
    if event == "start":
        n = bj["current_attempt"] + 1
        effect = next((e for e in before["effects"] if e["state"] == "approved"), None) or next((e for e in before["effects"] if e["state"] == "dispatched"), None)
        ok(aj["current_attempt"] == n, f"{where}: expected current_attempt {n}, got {aj['current_attempt']}")
        row = dict(
            job=jid,
            n=n,
            kind=set_.get("attempt_kind", "effect" if effect else "work"),
            effect_n=set_.get("attempt_effect", effect["n"] if effect else None),
            outcome=None,
            unit=f"velody-q-{jid}-a{n}",
            boot_id=BOOT,
            revision=bj["revision"],
        )
        ok(len(after["attempts"]) == len(before["attempts"]) + 1 and after["attempts"][:-1] == before["attempts"], f"{where}: expected one more attempt row")
        got = after["attempts"][-1] if after["attempts"] else {}
        for k, v in row.items():
            ok(got.get(k) == v, f"{where}: attempt row {k}: expected {v!r}, got {got.get(k)!r}")
        ok(TEXT.match(got.get("dispatched_at") or "") is not None, f"{where}: expected dispatched_at on the new attempt")
        ok(
            len(after["slots"]) == 1
            and after["slots"][0]["job"] == jid
            and after["slots"][0]["attempt_n"] == n
            and after["slots"][0]["resource"] == args.get("resource")
            and TEXT.match(after["slots"][0]["since"] or "") is not None,
            f"{where}: expected the slot {args.get('resource')} held by attempt {n} since now, got {after['slots']}",
        )
        check_effects(before, after, set_, where, aj, event, args)
    elif event in SETTLE:
        ok(len(after["attempts"]) == len(before["attempts"]), f"{where}: attempt rows {len(before['attempts'])} -> {len(after['attempts'])}")
        ok(after["slots"] == [], f"{where}: expected the slot freed by the settle commit, got {after['slots']}")
        for a, b in zip(before["attempts"], after["attempts"]):
            changed = {k for k in a if a[k] != b[k]}
            ok(changed <= set(EVIDENCE_COLS) | {"outcome"} and (a["n"] != bj["current_attempt"] or changed), f"{where}: attempt {a['n']} changed outside its outcome and evidence: {changed}")
            if a["n"] == bj["current_attempt"]:
                ok(b["outcome"] == OUTCOME[event], f"{where}: expected outcome {OUTCOME[event]!r} on attempt {a['n']}, got {b['outcome']!r}")
                for col in ("exit_result", "exit_code", "exit_status"):
                    ok(b[col] == args.get("exit", {}).get(col[5:]), f"{where}: expected {col} {args.get('exit', {}).get(col[5:])!r} on attempt {a['n']}, got {b[col]!r}")
                receipt = args.get("receipt")
                kept = receipt if a["effect_n"] is not None and receipt and receipt.get("n") == a["effect_n"] else None
                ok((canon(b["receipt"]) == kept) if kept else b["receipt"] == a["receipt"], f"{where}: the receipt on attempt {a['n']}: expected {kept!r} kept, else unchanged; got {b['receipt']!r}")
                ok((canon(b["result"]) == args["result"]) if "result" in args else b["result"] == a["result"], f"{where}: the ordinary result on attempt {a['n']}: got {b['result']!r}")
                ok(TEXT.match(b["recorded_at"] or "") is not None, f"{where}: expected recorded_at on attempt {a['n']}, got {b['recorded_at']!r}")
        check_effects(before, after, set_, where, aj, event, args)
    elif event == "launch_ok":
        att = after["attempts"][-1]
        if set_.get("launched_at"):
            ok(TEXT.match(att["launched_at"] or "") is not None, f"{where}: expected launched_at on the attempt")
        if set_.get("claim"):
            ok(att["claim"] == args["claim"], f"{where}: expected the observed claim on the attempt, got {att['claim']!r}")
    else:
        ok(after["attempts"] == before["attempts"], f"{where}: attempts changed: {diff(before['attempts'], after['attempts'], 'attempts.')}")
    ok(aj["current_attempt"] == bj["current_attempt"] + (1 if event == "start" else 0), f"{where}: current_attempt {bj['current_attempt']} -> {aj['current_attempt']} by {event}")
    check_effects(before, after, set_, where, aj, event, args)
    inc = 1
    ok(
        after["counters"]["latest_seq"] == before["counters"]["latest_seq"] + inc
        and after["counters"]["order_no"] == before["counters"]["order_no"]
        and after["counters"]["unfinished"] == before["counters"]["unfinished"] - (1 if bj["state"] in ACTIVE and want in TERMINAL else 0),
        f"{where}: counters {before['counters']} -> {after['counters']}",
    )
    ok(after["totals"] == dict(before["totals"], news=before["totals"]["news"] + inc), f"{where}: totals {before['totals']} -> {after['totals']}")


def check_effects(before, after, set_, where, aj, event, args):
    """Effect rows after the event: the states the entry names; a named row changes only where the event may touch it;
    a row the entry does not name is untouched."""
    named = {int(n): s for n, s in (set_.get("effects") or {}).items()}
    rows, old = {e["n"]: e for e in after["effects"]}, {e["n"]: e for e in before["effects"]}
    may = EFFECT_MAY.get(event, set()) | {"state"}
    if "effect_rows" in set_:
        want = [dict(job=aj["id"], n=e["n"], payload_hash=e["payload_hash"], receiver=e["receiver"], keyed=1 if e["keyed"] else 0, state="proposed") for e in set_["effect_rows"]]
        ok(
            len(after["effects"]) == len(want) and all(all(rows.get(e["n"], {}).get(k) == v for k, v in e.items()) for e in want),
            f"{where}: expected proposed effect rows {want}, got {after['effects']}",
        )
        return
    for n, s in named.items():
        ok(n in rows and rows[n]["state"] == s, f"{where}: expected effect {n} {s}, got {rows.get(n, {}).get('state')!r}")
        if n in old:
            changed = {k for k in old[n] if old[n][k] != rows[n][k]}
            ok(changed <= may, f"{where}: effect {n} changed outside {sorted(may)} by {event}: {sorted(changed)}")
        if event == "approve" and s == "approved":
            ok(TEXT.match(rows[n]["approved_at"] or "") is not None, f"{where}: expected approved_at on effect {n}, got {rows[n]['approved_at']!r}")
        if event in ("exit_ok", "exit_fatal") and s in ("applied", "not_applied") and old.get(n, {}).get("state") != s:
            ok(TEXT.match(rows[n]["receipt_at"] or "") is not None, f"{where}: expected receipt_at on effect {n} settled by its receipt, got {rows[n]['receipt_at']!r}")
    for n, s in named.items():
        if event in RESOLVED and (s in ("applied", "not_applied") or event == "resolve_dismiss"):  # his answer is recorded on the effect he answered
            ok(rows[n].get("resolved") == RESOLVED[event], f"{where}: expected effect {n} resolved {RESOLVED[event]!r}, got {rows[n].get('resolved')!r}")
    for n, r in (set_.get("resolved") or {}).items():
        ok(rows.get(int(n), {}).get("resolved") == r, f"{where}: expected effect {n} resolved {r!r}, got {rows.get(int(n), {}).get('resolved')!r}")
    if "receiver_key" in set_:
        e = rows[next(iter(named))]
        key = hashlib.sha256("\n".join(["velody-queue-effect-v1", aj["id"], str(aj["revision"]), str(e["n"]), e["payload_hash"]]).encode()).hexdigest()
        ok(e.get("receiver_key") == key, f"{where}: receiver_key is not the section 7 SHA-256")
    for n, flag in (set_.get("effect_attempt") or {}).items():
        ok(rows[int(n)].get("attempt_n") == aj["current_attempt"] and rows[int(n)].get("dispatched_at"), f"{where}: expected effect {n} dispatched at attempt {aj['current_attempt']}")
    for n, r in rows.items():
        if n not in named:
            ok(n in old and old[n] == r, f"{where}: effect {n} changed by {event}: {diff(old.get(n, {}), r)}")
    if set_.get("effects_none") or not named and not before["effects"]:
        ok(not after["effects"], f"{where}: effect rows appeared: {after['effects']}")


OUT_KINDS = ("state", "code", "stored", "stored_job", "merged", "new", "replaced", "new_job", "evidence")
OUTCOME = {
    "never_ran": "never_ran",
    "exit_ok": "success",
    "exit_proposal": "proposal",
    "exit_retryable": "retryable",
    "exit_fatal": "fatal",
    "attempt_lost": "lost",
    "effect_unknown": "unknown",
    "stop_confirmed": "lost",
}
# columns of effects that an event may touch beside state; an event not named here touches none
EFFECT_MAY = {
    "approve": {"approved_at", "receiver_key"},
    "start": {"attempt_n", "dispatched_at"},
    "exit_ok": {"resolved", "receipt_at"},
    "exit_fatal": {"resolved", "receipt_at"},
    "resolve_applied": {"resolved", "receipt_at"},
    "resolve_not_applied": {"resolved", "receipt_at"},
    "resolve_dismiss": {"resolved"},
}
RESOLVED = {"resolve_applied": "applied", "resolve_not_applied": "not_applied", "resolve_dismiss": "dismiss"}
ADMISSIONS = ("stored", "merged", "new", "replaced")  # the kinds of out that an admission answers
ADMIT_EVENTS = ("enqueue", "merge", "replace")


def admission_cmd(kind, ctx, want):
    if kind == "enqueue":
        if "code" in want:
            return dict(cmd="admit", key=ctx["key"], order=dict(ctx["order"], title="Another title"))
        return dict(cmd="admit", key=ctx["key"], order=ctx["order"])
    if kind == "merge":
        return dict(cmd="admit", key=ctx["key"] + "-merge", order=dict(ctx["order"], title="Merged title", request=dict(ctx["order"]["request"], label="merged"), device="demo-tablet"))
    keys = [ctx["match"]] + ([ctx["match"] + "-second"] if ctx.get("second") else [])
    return dict(cmd="admit", key=ctx["key"] + "-next", order=new_order(ctx["tag"] + "-next", ctx["match"] + "-next", keys, "Later podcast"))


def raise_admission(drive, reader, jid, kind, ctx, want):
    before = reader.snap(jid)
    t0 = time.time()
    answer = drive.cmd(**admission_cmd(kind, ctx, want))
    return answer, before, reader.snap(jid), (t0, time.time())


def check_outcome(answer, before, after, event, args, want, set_, where, reader, ctx, nows, drive=None, jid=None):
    kind = next(k for k in OUT_KINDS if k in want)
    bj = before["job"]
    jid = jid or bj["id"]
    if kind == "code" or (want.get("or_refused") and isinstance(answer, dict) and answer.get("ok") is False):
        ok(isinstance(answer, dict) and answer.get("ok") is False, f"{where}: expected a refusal ({want.get('code')}), got {answer}")
        ok(kind != "code" or want["code"] == "*" or answer.get("code") == want["code"], f"{where}: expected refusal code {want['code']}, got {answer.get('code')}")
        ok(before == after, f"{where}: a refused event changed the file: {xdiff(before, after)} {diff(before['counters'], after['counters'], 'counters.')}")
        if set_.get("other_slot"):
            ok(reader.rows("SELECT 1 FROM slots WHERE job=?", (ctx["filler"],)), f"{where}: the refused start threw the other job's slot away")
        return
    ok(isinstance(answer, dict) and answer.get("ok") is True, f"{where}: expected acceptance, got {answer}")
    for k, v in (set_.get("answer") or {}).items():
        ok(answer.get(k) == v, f"{where}: expected {k}={v!r} in the answer, got {answer}")
    if kind == "state" and want["state"] != "=" and want["state"] != bj["state"]:
        return check_move(answer, before, after, event, args, want["state"], set_, where, ctx, nows)
    if kind == "stored":
        ok(answer.get("id") == jid and answer.get("again") is True and answer.get("merged") is False and answer.get("replaced") == [], f"{where}: expected the stored answer, got {answer}")
        return check_same(before, after, where)
    if kind == "stored_job":
        ok(answer.get("already") is True and answer.get("id") == ctx["retry"] and answer.get("retry_of") == jid, f"{where}: expected the job made by the first retry, got {answer}")
        return check_same(before, after, where)
    if kind == "new_job":
        return check_new_job(answer, before, after, reader, where)
    if kind in ADMISSIONS:
        return check_admission(answer, before, after, reader, event, kind, where, nows, ctx)
    if kind == "evidence":
        return run_evidence(drive, reader, jid, event, args, set_, where, (answer, before, after))
    return check_nonmove(answer, before, after, event, args, want, set_, where, nows)


def check_same(before, after, where):
    ok(before == after, f"{where}: nothing should be written: {xdiff(before, after)} {diff(before['counters'], after['counters'], 'counters.')}")


def check_nonmove(answer, before, after, event, args, want, set_, where, nows):
    bj, aj = before["job"], after["job"]
    ok(answer.get("state") == bj["state"] and answer.get("version") == aj["version"], f"{where}: expected the job's own state and version in the answer, got {answer}")
    if want.get("again"):
        ok(answer.get("already") is True, f"{where}: expected already true, got {answer}")
        return check_same(before, after, where)
    if not want.get("changed"):
        ok(not answer.get("changed"), f"{where}: expected changed false, got {answer}")
        return check_same(before, after, where)
    changed = {c for c in bj if bj[c] != aj[c]}
    must, may = set(set_.get("job_must", [])), set(set_.get("job_may", ["version"]))
    ok(must <= changed, f"{where}: expected {sorted(must)} to change, changed {sorted(changed)}")
    ok(changed <= must | may, f"{where}: changed {sorted(changed)} outside {sorted(must | may)}")
    ok(
        aj["version"] in ((bj["version"], bj["version"] + 1) if set_.get("version", "either") == "either" else (bj["version"] + 1,) if set_["version"] == "+1" else (bj["version"],)),
        f"{where}: version {bj['version']} -> {aj['version']}, expected {set_.get('version', 'either')}",
    )
    fills = set_.get("attempt_fill") or []
    ok(len(after["attempts"]) == len(before["attempts"]), f"{where}: attempt rows appeared or went")
    for a, b in zip(before["attempts"], after["attempts"]):
        ch = {k for k in a if a[k] != b[k]}
        f = next((x for x in fills if x["n"] == a["n"]), None)
        if f:
            ok(ch == set(f["cols"]) and all(a[c] is None and b[c] is not None for c in f["cols"]), f"{where}: expected {f['cols']} filled on attempt {a['n']}, changed {sorted(ch)}")
        else:
            ok(not ch, f"{where}: attempt {a['n']} changed: {sorted(ch)}")
    ok(after["slots"] == before["slots"], f"{where}: slots changed: {after['slots']}")
    rows = {e["n"]: e for e in after["effects"]}
    for n, s in (set_.get("effects") or {}).items():
        ok(rows.get(int(n), {}).get("state") == s, f"{where}: expected effect {n} {s}, got {rows.get(int(n), {}).get('state')!r}")
    if "effects" not in set_:
        ok(after["effects"] == before["effects"], f"{where}: effects changed: {diff(before['effects'], after['effects'], 'effects.')}")
    if set_.get("news_told") == "all":
        ok(before["news"] and len(after["news"]) == len(before["news"]) and all(n["told"] == 1 for n in after["news"]), f"{where}: expected the job's news flagged told, got {after['news']}")
    else:
        ok(after["news"] == before["news"], f"{where}: news changed: {diff(before['news'], after['news'], 'news.')}")
    ok(before["counters"] == after["counters"] and before["totals"] == after["totals"], f"{where}: counters or totals changed: {before['counters']} -> {after['counters']}")
    for col, d in (set_.get("timers") or {}).items():
        check_timer(aj[col], d, nows, where, col)


def run_evidence(drive, reader, jid, event, args, set_, where, first=None):
    """Section 2: late evidence fills empty columns of the named attempt, a receipt only of its effect, and
    never overwrites; the job, its slot, its news and the counters do not move. The second time nothing is written."""
    answer, before, after = first or raise_event(drive, reader, jid, event, args)[:3]
    bj, aj = before["job"], after["job"]
    ok(answer.get("state") == bj["state"] and answer.get("version") == bj["version"] == aj["version"], f"{where}: evidence moved the job: {answer} {diff(bj, aj, 'job.')}")
    att = next((a for a in before["attempts"] if a["n"] == args.get("attempt")), None)
    if att is None or att["outcome"] is None and not (event == "launch_ok" and att["launched_at"] is None):
        check_same(before, after, where)
    else:
        want = dict(att)
        for col in ("exit_result", "exit_code", "exit_status"):
            if att[col] is None and "exit" in args and att["outcome"] is not None:
                want[col] = args["exit"][col[5:]]
        if event == "launch_ok" and att["launched_at"] is None:
            want["launched_at"] = "<set>"
        ok(len(after["attempts"]) == len(before["attempts"]), f"{where}: attempt rows appeared or went")
        for a, b in zip(before["attempts"], after["attempts"]):
            if a["n"] != att["n"]:
                ok(a == b, f"{where}: attempt {a['n']} changed: {diff(a, b)}")
                continue
            for k in a:
                if k in ("result", "receipt"):
                    kept = a[k] is None and k in args and (k == "result" or (att["effect_n"] is not None and args[k]["n"] == att["effect_n"]))
                    ok(
                        (a[k] is None and canon(b[k]) == args[k]) if kept and att["outcome"] is not None else canon(a[k]) == canon(b[k]),
                        f"{where}: attempt {a['n']} {k}: {'expected kept' if kept else 'expected unchanged'}, {a[k]!r} -> {b[k]!r}",
                    )
                elif want.get(k) == "<set>":
                    ok(TEXT.match(b[k] or "") is not None, f"{where}: expected {k} filled on attempt {a['n']}, got {b[k]!r}")
                else:
                    ok(b[k] == want.get(k, a[k]), f"{where}: attempt {a['n']} {k}: expected {want.get(k, a[k])!r}, got {b[k]!r}")
        rest = lambda s: {k: v for k, v in s.items() if k != "attempts"}
        ok(rest(before) == rest(after), f"{where}: evidence changed the job, its news or the counters: {diff(rest(before), rest(after))}")
        again, _, after2, _ = raise_event(drive, reader, jid, event, args)
        ok(after2 == after and not again.get("changed"), f"{where}: late evidence given a second time wrote something: {xdiff(after, after2)}")


def check_new_job(answer, before, after, reader, where):
    """Section 6.4: one linked job with the original parameters, a new id, a new age, a new order number, the last place."""
    jid, bj = before["job"]["id"], before["job"]
    y = answer.get("id")
    ok(y and y != jid and answer.get("retry_of") == jid and answer.get("state") == "queued" and answer.get("version") == 1, f"{where}: expected a new queued job linked by retry_of, got {answer}")
    ok(xdiff(before, after) == "", f"{where}: the original job changed: {xdiff(before, after)}")
    check_fresh_job(
        reader,
        y,
        {"kind": bj["kind"], "request": canon(bj["request"]), "title": bj["title"], "device": bj["device"], "gpu": bj["gpu"], "match_key": bj["match_key"], "replaces": canon(bj["replaces"])},
        where,
        retry_of=jid,
    )
    ys = reader.snap(y)
    ok(ys["job"]["seq"] > bj["seq"] and ys["job"]["order_no"] == before["counters"]["order_no"] + 1, f"{where}: new job should take the last place")
    ok(
        after["counters"]["latest_seq"] == before["counters"]["latest_seq"] + 1
        and after["counters"]["order_no"] == before["counters"]["order_no"] + 1
        and after["totals"] == dict(before["totals"], jobs=before["totals"]["jobs"] + 1, news=before["totals"]["news"] + 1),
        f"{where}: counters {before['counters']} -> {after['counters']}",
    )


def check_admission(answer, before, after, reader, event, kind, where, nows, ctx=None):
    """kind: merged into this job, a new job (this one untouched), or this one replaced by the new job."""
    bj, aj, jid = before["job"], after["job"], before["job"]["id"]
    y = answer.get("id")
    if kind == "merged":
        ok(y == jid and answer.get("merged") is True and answer.get("replaced") == [], f"{where}: expected the order merged into this job, got {answer}")
        for col in ("state", "seq", "current_attempt", "admitted_at", "gpu", "kind", "match_key", "replaces", "strict"):
            ok(aj[col] == bj[col], f"{where}: merge changed {col}")
        ok(
            aj["revision"] == bj["revision"] + 1 and aj["version"] == bj["version"] + 1 and aj["never_ran"] == 0,
            f"{where}: merge should raise revision and version and reset never_ran: {diff(bj, aj, 'job.')}",
        )
        check_timer(aj["age_deadline"], 3600, nows, where, "age_deadline after the merge")
        if bj["state"] == "retry_wait":
            check_timer(aj["retry_at"], 0, nows, where, "retry_at of a merged retry_wait job (due now)")
        else:
            ok(aj["retry_at"] is None or abs(parse_stamp(aj["retry_at"]) - nows[0]) <= 2, f"{where}: a merged queued job keeps retry_at empty or due now, got {aj['retry_at']!r}")
        ok(aj["order_no"] == before["counters"]["order_no"] + 1, f"{where}: merge should take the next order number, got {aj['order_no']}")
        ok(
            canon(aj["request"]) == {"since": "2026-12-21", "until": "2026-12-27", "about": "gardening", "label": "merged"} and aj["title"] == "Merged title" and aj["device"] == "demo-tablet",
            f"{where}: merge should take the new parameters, title and device: {aj['request']!r} {aj['title']!r} {aj['device']!r}",
        )
        ok(
            after["attempts"] == [] and after["slots"] == before["slots"] and after["effects"] == before["effects"],
            f"{where}: the old revision's attempt rows should be gone, effects and slots untouched",
        )
        ok(len(after["news"]) == len(before["news"]) + 1 and after["news"][-1]["state"] == bj["state"], f"{where}: merge should commit news of the job's state")
        ok(
            after["counters"]["latest_seq"] == before["counters"]["latest_seq"] + 1
            and after["counters"]["order_no"] == before["counters"]["order_no"] + 1
            and after["totals"] == dict(before["totals"], news=before["totals"]["news"] + 1, keys=before["totals"]["keys"] + 1),
            f"{where}: counters {before['counters']} -> {after['counters']}",
        )
        return
    ok(y and y != jid and answer.get("merged") is False, f"{where}: expected a new job, got {answer}")
    check_fresh_job(reader, y, admission_cmd(event, ctx, {})["order"], where, key=ctx["key"] + ("-merge" if event == "merge" else "-next"))
    if kind == "new":
        ok(answer.get("replaced") == [], f"{where}: expected no replacement, got {answer}")
        ok(xdiff(before, after) == "", f"{where}: the order touched this job: {xdiff(before, after)}")
        return check_admission_counters(before, after, where, 1, 1)
    want = [jid] + ([ctx["second"]] if ctx.get("second") else [])
    ok(sorted(answer.get("replaced") or []) == sorted(want), f"{where}: expected the new job to replace {want}, got {answer}")
    if ctx.get("second"):
        sj = reader.one("SELECT state, replaced_by, told_at, ended_at FROM jobs WHERE id=?", (ctx["second"],))
        ok(
            sj["state"] == "replaced"
            and sj["replaced_by"] == y
            and TEXT.match(sj["told_at"] or "") is not None
            and TEXT.match(sj["ended_at"] or "") is not None
            and reader.value("SELECT told FROM news WHERE job=? AND state='replaced'", (ctx["second"],)) == 1,
            f"{where}: the second waiting job of a listed key should be replaced and told too, got {sj}",
        )
    ok(
        aj["state"] == "replaced"
        and aj["version"] == bj["version"] + 1
        and aj["replaced_by"] == y
        and TEXT.match(aj["ended_at"] or "") is not None
        and TEXT.match(aj["told_at"] or "") is not None
        and aj["retry_at"] is None,
        f"{where}: the replaced job is not as section 1 step 3 says: {diff(bj, aj, 'job.')}",
    )
    grown = after["news"][len(before["news"]) :]
    ok(len(grown) == 1 and grown[0]["state"] == "replaced" and grown[0]["told"] == 1, f"{where}: expected unspoken news of the replacement, got {grown}")
    ok(after["attempts"] == before["attempts"] and after["effects"] == before["effects"] and after["slots"] == before["slots"], f"{where}: replacement touched children")
    k = 2 if ctx.get("second") else 1  # waiting jobs replaced: each adds a news row and frees a place
    return check_admission_counters(before, after, where, k + 1, 1 - k)


def check_admission_counters(before, after, where, news, unfinished):
    ok(
        after["counters"]
        == dict(before["counters"], latest_seq=before["counters"]["latest_seq"] + news, order_no=before["counters"]["order_no"] + 1, unfinished=before["counters"]["unfinished"] + unfinished)
        and after["totals"] == dict(before["totals"], jobs=before["totals"]["jobs"] + 1, news=before["totals"]["news"] + news, keys=before["totals"]["keys"] + 1),
        f"{where}: the new job's counters {before['counters']} -> {after['counters']}; totals {before['totals']} -> {after['totals']}",
    )


def expect_cell(state, event):
    """What a cell demands on the job of its default way: (out, set, args or 'evidence', path, order)."""
    key, cell = (state, event), CELLS[(state, event)]
    if key in DEFAULT:
        e = DEFAULT[key]
        return e["out"], e.get("set", {}), e.get("args"), e["path"], e.get("order")
    if cell["kind"] == "refuse":
        return {"code": cell["code"]}, {}, None, state, None
    if cell["kind"] == "move":
        return {"state": cell["next"][0]}, {}, None, state, None
    if cell["write_text"] == "Section 2 evidence only.":
        return {"evidence": True}, {}, "evidence", state, None
    if event == "enqueue":
        return {"stored": True}, {}, None, state, None
    if event in ("merge", "replace"):
        return {"new": True}, {"new": True}, None, state, None
    if cell["writes"]["job"]:
        return {"state": "=", "changed": True}, {"job_must": ["stop_escalated_at"]}, None, state, None
    return {"state": "=", "changed": False}, {}, None, state, None


def remove_jobs(reader, ids):
    for jid in ids:
        for table in ("news", "attempts", "effects", "slots", "order_keys"):
            reader.con.execute(f"DELETE FROM {table} WHERE job=?", (jid,))
        reader.con.execute("DELETE FROM jobs WHERE id=?", (jid,))


def job_ids(reader):
    return {r["id"] for r in reader.rows("SELECT id FROM jobs")}


def run_branch(drive, reader, entry, label):
    """One entry of branches.json: its way, then its event with its arguments, compared with what it expects."""
    state, event = entry["cell"].split(" × ")
    ctx = run_steps(drive, reader, fresh_job(drive, reader, entry.get("order")), BYPATH[entry["path"]] if isinstance(entry["path"], str) else entry["path"], label)
    jid = ctx["rival"] if entry.get("subject") == "rival" else ctx["id"]
    snap = reader.snap(jid)
    ok(snap["job"]["state"] == state, f"{label}: the way ended in {snap['job']['state']}, expected {state}")
    check_pre(snap, entry.get("pre"), label)
    set_ = entry.get("set", {})
    kind = next(k for k in OUT_KINDS if k in entry["out"])
    if kind in ("state", "merged"):
        move_back(reader, jid, set_.get("timers", {}))
    if kind in ADMISSIONS or event in ADMIT_EVENTS:
        answer, before, after, nows = raise_admission(drive, reader, jid, event, ctx, entry["out"])
        check_outcome(answer, before, after, event, {}, entry["out"], set_, label, reader, ctx, nows)
    else:
        base = evidence_args(event, snap) if kind == "evidence" else default_args(event, snap)
        args = dict(base, **entry["args"]) if entry.get("args") else base
        answer, before, after, nows = raise_event(drive, reader, jid, event, args)
        check_outcome(answer, before, after, event, args, entry["out"], set_, label, reader, ctx, nows, drive, jid)
    return ctx


# ---- the walk: every cell on its default way, and every branch on its own way ----
def walk_cells(drive, reader, events):
    done = 0
    for state in STATES:
        for event in events:
            ids, label = job_ids(reader), f"{state} x {event}"
            want, set_, args, path, order = expect_cell(state, event)
            ctx = run_steps(drive, reader, fresh_job(drive, reader, order), BYPATH[path] if isinstance(path, str) else path, label)
            jid = ctx["id"]
            found = reader.snap(jid)["job"]["state"]
            ok(found == state, f"{label}: the way ended in {found}")
            kind = next(k for k in OUT_KINDS if k in want)
            if kind in ("state", "merged"):
                move_back(reader, jid, set_.get("timers", {}))
            if kind in ADMISSIONS or event in ADMIT_EVENTS:
                answer, before, after, nows = raise_admission(drive, reader, jid, event, ctx, want)
                check_outcome(answer, before, after, event, {}, want, set_, label, reader, ctx, nows)
            elif kind == "evidence":
                run_evidence(drive, reader, jid, event, evidence_args(event, reader.snap(jid)), set_, label)
            else:
                a = dict(default_args(event, reader.snap(jid)), **(args or {}))
                answer, before, after, nows = raise_event(drive, reader, jid, event, a)
                check_outcome(answer, before, after, event, a, want, set_, label, reader, ctx, nows, drive, jid)
            done += 1
            # The walk leaves jobs that hold slots and unfinished jobs; there are four resources and
            # 32 places, so after every cell the harness removes what the cell made (each cell is
            # checked before this). The service itself never deletes this way.
            remove_jobs(reader, job_ids(reader) - ids)
    return done


def walk_branches(drive, reader, events):
    done = 0
    restored = set()
    for e in BRANCHES["entries"]:
        state, event = e["cell"].split(" × ")
        if event not in events or e.get("default"):
            continue
        ids, label = job_ids(reader), f"{state} x {event} [{e['name']}]"
        ctx = run_branch(drive, reader, e, label)
        if (state, event) == ("failed", "user_retry"):
            source = reader.snap(ctx["id"])
            if source["job"]["restored"]:
                kind = source["job"]["kind"]
                want = {"new_job": True} if kind == "podcast" else {"code": "retry_conflict"}
                ok(e["out"] == want, f"{label}: restored {kind} should give {want}, got {e['out']}")
                restored.add((kind, bool(source["effects"])))
        done += 1
        remove_jobs(reader, job_ids(reader) - ids - ({ctx["retry"]} if ctx["retry"] else set()))
    if "user_retry" in events:
        missing = {(kind, effects) for kind in ("podcast", "later") for effects in (False, True)} - restored
        ok(not missing, f"missing restored retry probes (kind, has effects): {sorted(missing)}")
    return done


def walk_row(group, part):
    d = scratch(f"walk-{group}-{part}")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    reader = Reader(folder)
    try:
        n = walk_cells(drive, reader, BY[group]) if part == "cells" else walk_branches(drive, reader, BY[group])
    finally:
        drive.close()
        reader.close()
    return f"{n} {part} of {group}: every move, stay and refusal as store_matrix.json and store_branches.json say"


ROWS = {}


def row(name):
    def keep(fn):
        ROWS[name] = fn
        return fn

    return keep


def design_section(number):
    match = re.search(rf"^## {number} [^\n]*\n(.*?)(?=^## |\Z)", DOC.read_text(encoding="utf-8"), re.M | re.S)
    ok(match, f"missing section {number} of {DOC}")
    return match[1]


def table_columns(con):
    tables = con.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT GLOB 'sqlite_*'")
    return {name: {col for (col,) in con.execute("SELECT name FROM pragma_table_xinfo(?)", (name,))} for (name,) in tables}


def check_schema(reader):
    # Section 10 labels its complete schema '1'. The file format reached it at
    # version 2: migration 1 created meta alone. Use the document for the DDL only.
    block = re.search(r"^```sql\n(.*?)\n```", design_section(10), re.M | re.S)
    ok(block, "missing section 10 schema")
    with closing(sqlite3.connect(":memory:")) as design:
        for statement in block[1].split(";"):
            if statement.strip():
                ok(re.fullmatch(r"CREATE TABLE \w+\s*\(.*\)", statement.strip(), re.S), f"expected CREATE TABLE in section 10, got {statement!r}")
                design.execute(statement)
        want = table_columns(design)
    got = table_columns(reader.con)
    ok(len(want) == 8 and want.keys() == got.keys(), f"expected the eight section 10 tables {sorted(want)}, got {sorted(got)}")
    for table, columns in want.items():
        ok(columns == got[table], f"{table}: expected section 10 columns {sorted(columns)}, got {sorted(got[table])}")
    version = reader.value("PRAGMA user_version")
    mode = reader.value("PRAGMA journal_mode")
    ok(version == 2, f"expected user_version 2, got {version}")
    ok(mode == "wal", f"expected WAL, got {mode}")
    ok(reader.value("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name='jobs_terminal' AND tbl_name='jobs'") == 1, "missing jobs_terminal trigger on jobs")


@row("T01")
def fresh_file_schema():
    folder = os.path.join(scratch("fresh-schema"), "data")
    ok(Drive(folder).close() == 0, "store-drive did not close cleanly after creating the file")
    with closing(Reader(folder)) as reader:
        check_schema(reader)
    return "fresh file has exactly the eight section 10 tables and columns, user_version 2, WAL and jobs_terminal"


@row("the file refuses a change of a terminal job and unknown states")
def terminal_and_unknown_states_are_refused():
    d = scratch("terminal")
    drive = Drive(os.path.join(d, "data"))
    r = Reader(os.path.join(d, "data"))
    ids = [admit(drive, f"probe{i}")["id"] for i in range(3)]
    cancelled = admit(drive, "gone")["id"]
    apply_cmd(drive, r, cancelled, "cancel")
    probes = [
        ("UPDATE jobs SET state='running' WHERE id=?", (cancelled,), "terminal"),
        ("UPDATE jobs SET state='succeeded' WHERE id=?", (cancelled,), "terminal"),
        (
            "INSERT INTO jobs (id, seq, order_no, kind, strict, request, title, device, match_key, replaces, state, version, revision,"
            " admitted_at, result_state) VALUES ('q-raw', 9999, 9999, 'podcast', 0, '{}', 't', 'd', 'm', '[]', 'bogus', 1, 1, 'x', 'ordinary')",
            (),
            "CHECK",
        ),
    ]
    for sql, args, word in probes:
        try:
            r.con.execute(sql, args)
            ok(False, f"a raw write the file does not allow went through: {sql[:60]}")
        except sqlite3.IntegrityError as e:
            ok(word in str(e), f"raw write {sql[:50]} refused with {e!r}, expected {word!r} in the message")
    r.con.execute("UPDATE jobs SET state='expired' WHERE id=?", (ids[1],))
    ok(r.one("SELECT state FROM jobs WHERE id=?", (ids[1],))["state"] == "expired", "a raw change of a job that is not terminal was refused by the file")
    ok(apply_cmd(drive, r, ids[2], "cancel").get("state") == "cancelled", "the service should still work after the raw probes")
    drive.close()
    return "the file refuses a change of a terminal job's state and a state it does not know; other raw changes pass"


@row("T03")
def matrix_and_branch_coverage():
    try:
        return check_matrix(design_section(3), MATRIX, BRANCHES, OUT_KINDS)
    except ValueError as error:
        raise Fail(str(error)) from error


@row("gateway cells")
def gateway_cells():
    return walk_row("gateway", "cells")


@row("gateway branches")
def gateway_branches():
    return walk_row("gateway", "branches")


@row("scheduler cells")
def scheduler_cells():
    return walk_row("scheduler", "cells")


@row("scheduler branches")
def scheduler_branches():
    return walk_row("scheduler", "branches")


@row("recovery cells")
def recovery_cells():
    return walk_row("recovery", "cells")


@row("recovery branches")
def recovery_branches():
    return walk_row("recovery", "branches")


def apply_cmd(drive, reader, jid, event, args=None):
    """An event of the way, with the arguments fixed above and the job's version."""
    before = reader.snap(jid)
    return drive.cmd(cmd="apply", id=jid, v=before["job"]["version"], event=event, args=dict(default_args(event, before), **(args or {})))


def path(drive, reader, state, way=None, **more):
    """A way to a state, on a job of this row: the default way, or the named way of branches.json."""
    ctx = run_steps(drive, reader, fresh_job(drive, reader, **more), BYPATH[way or state], f"way to {state}")
    ok(reader.snap(ctx["id"])["job"]["state"] == state, f"the way to {state} ended in {reader.snap(ctx['id'])['job']['state']}")
    return ctx["id"], ctx["tag"]


@row("T10")
def driver_follows_the_live_store():
    """Change the file behind the open driver. Identical command histories must now give different answers."""
    folder = os.path.join(scratch("driver"), "data")
    with closing(Drive(folder)) as drive, closing(Reader(folder)) as reader:
        waiting, ended = (fresh_job(drive, reader) for _ in range(2))
        # Neither change passed through the driver. Fence both at the same new
        # version so that the current cancel is decided by state, not by version.
        reader.con.execute("UPDATE jobs SET version=version+1, title='Changed in the file' WHERE id=?", (waiting["id"],))
        reader.con.execute("UPDATE jobs SET version=version+1, state='expired', ended_at=? WHERE id=?", (stamp(), ended["id"]))
        for ctx, state, want in ((ended, "expired", {"code": "terminal"}), (waiting, "queued", {"state": "cancelled"})):
            jid = ctx["id"]
            before = reader.snap(jid)
            shown = drive.cmd(cmd="get", id=jid)
            job = shown.get("job") or {}
            ok(shown.get("ok") and job.get("state") == state and job.get("title") == before["job"]["title"], f"get ignored the live {state} job: {shown}")
            stale = drive.cmd(cmd="apply", id=jid, v=before["job"]["version"] - 1, event="cancel", args={})
            check_outcome(stale, before, reader.snap(jid), "cancel", {}, {"code": "stale"}, {}, f"stale cancel of {state}", reader, ctx, ())
            answer, before, after, nows = raise_event(drive, reader, jid, "cancel", {})
            check_outcome(answer, before, after, "cancel", {}, want, {}, f"current cancel of {state}", reader, ctx, nows)
    return "get and apply follow independently changed rows: both stale versions refused, only the waiting job cancelled"


@row("stale versions and unknown arguments are refused")
def stale_version_and_bad_args():
    d = scratch("stale")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    jid = admit(drive, "a")["id"]
    before = r.snap(jid)
    stale = drive.cmd(cmd="apply", id=jid, v=before["job"]["version"] - 1, event="cancel", args={})
    ok(stale.get("ok") is False and stale.get("code") == "stale", f"expected a stale version refused as stale, got {stale}")
    ok(r.snap(jid) == before, "a refused stale event changed the file")
    unknown = drive.cmd(cmd="apply", id=jid, v=before["job"]["version"], event="cancel", args={"attempt": 1})
    ok(unknown.get("ok") is False and unknown.get("code") == "bad_args" and r.snap(jid) == before, f"an argument the plan does not fix should be refused bad_args, got {unknown}")
    good = apply_cmd(drive, r, jid, "cancel")
    ok(good.get("ok") and r.one("SELECT state FROM jobs WHERE id=?", (jid,))["state"] == "cancelled", f"the same event at the current version should apply: {good}")
    drive.close()
    return "an event at a stale version is refused stale and writes nothing; an argument the plan does not fix is bad_args; the current one applies"


def kill_run(seed, script):
    """One `kill -9` at a random point of a flood without end, then a start on the same folder."""
    rnd = random.Random(seed)
    d = scratch(f"kill-{script}-{seed}")
    folder, log = os.path.join(d, "data"), os.path.join(d, "drive.log")
    drive = Drive(folder, log_path=log)
    drive.proc.stdin.write(json.dumps({"cmd": "flood", "n": 0, "threads": 4, "script": script}) + "\n")
    drive.proc.stdin.flush()
    end = time.monotonic() + 20
    while len(drive.lines) < 2 and time.monotonic() < end:  # the first accepted job: the flood is under way
        time.sleep(0.002)
    ok(len(drive.lines) >= 2, f"the flood never accepted a job; log: {open(log, errors='replace').read()[-300:]}")
    time.sleep(rnd.uniform(0.01, 0.5))  # a random point of the flood
    drive.proc.kill()
    drive.proc.wait()
    with drive.lock:
        lines = list(drive.lines)
    drive.log.close()
    announced = []
    for line in lines:
        try:
            a = json.loads(line)
        except ValueError:
            continue
        if a.get("flood") and a.get("ok"):
            announced.append(a)
    again = Drive(folder, log_path=log)
    counters, startup = again.cmd(cmd="counters"), again.opened.get("startup")
    again.close()
    return {"folder": folder, "announced": announced, "startup": startup, "counters": counters}


def kill_many(script):
    with concurrent.futures.ThreadPoolExecutor(16) as pool:
        return list(pool.map(lambda seed: kill_run(seed, script), range(200)))


@row("sudden ends under admit and cancel")
def kill_admit_cancel():
    results = kill_many("admit_cancel")
    total = check_restarts(results, check_kill_admissions)
    return f"200 sudden ends under four writers: {total} accepted jobs all present, none half accepted, every file intact"


def check_restarts(results, check):
    total = 0
    for res in results:
        reader = Reader(res["folder"])
        try:
            total += check(res, reader)
        finally:
            reader.close()
    return total


def check_kill_admissions(res, r):
    ok(r.value("PRAGMA quick_check") == "ok", "the file is not intact after the sudden end")
    ok(r.value("PRAGMA journal_mode") == "wal", "the file is not in WAL mode")
    states = {x["state"] for x in r.rows("SELECT DISTINCT state FROM jobs")}
    ok(states <= set(STATES), f"jobs in states the table does not know: {sorted(states - set(STATES))}")
    jobs = {j["id"]: j["state"] for j in r.rows("SELECT id, state FROM jobs")}
    for a in res["announced"]:
        ok(a["id"] in jobs and jobs[a["id"]] == a["state"], f"an accepted job is missing or changed after the sudden end: {a}")
    ok(
        r.value("SELECT count(*) FROM jobs j WHERE NOT EXISTS (SELECT 1 FROM news n WHERE n.job = j.id AND n.state = 'queued') OR NOT EXISTS (SELECT 1 FROM order_keys k WHERE k.job = j.id)") == 0,
        "jobs only half accepted (no admission news or no order key)",
    )
    ok(r.value("SELECT count(*) FROM (SELECT seq FROM jobs GROUP BY seq HAVING count(*) > 1)") == 0, "two jobs with one seq")
    ok(r.value("SELECT count(*) FROM (SELECT order_no FROM jobs GROUP BY order_no HAVING count(*) > 1)") == 0, "two jobs with one order_no")
    ok(r.value("SELECT count(*) FROM order_keys") == len(jobs), "order keys and jobs differ in number")
    ok(
        res["counters"].get("ok") and res["counters"]["latest_seq"] >= len(res["announced"]) and res["counters"]["order_no"] == r.value("SELECT max(order_no) FROM jobs") == len(jobs),
        f"counters after the restart: {res['counters']} for {len(jobs)} jobs",
    )
    return len(res["announced"])


@row("sudden ends under admit, start and exit_ok")
def kill_admit_start_exit_ok():
    results = kill_many("admit_start_exit_ok")
    total = check_restarts(results, check_kill_starts)
    return f"200 sudden ends under admit, start and exit_ok: {total} accepted jobs, every starting job with attempt and slot together, the start finds them"


def check_kill_starts(res, r):
    ok(r.value("PRAGMA quick_check") == "ok", "the file is not intact after the sudden end")
    jobs = {j["id"]: j["state"] for j in r.rows("SELECT id, state FROM jobs")}
    for a in res["announced"]:
        ok(a["id"] in jobs and jobs[a["id"]] == a["state"], f"an accepted job is missing or changed after the sudden end: {a}")
    ok(r.value("SELECT count(*) FROM jobs WHERE state NOT IN ('queued','starting','succeeded')") == 0, f"jobs in other states after admit, start, exit_ok: {sorted(set(jobs.values()))}")
    ok(
        r.value(
            "SELECT count(*) FROM jobs j WHERE j.state = 'queued' AND (j.current_attempt <> 0 OR EXISTS (SELECT 1 FROM attempts a WHERE a.job = j.id)"
            " OR EXISTS (SELECT 1 FROM slots s WHERE s.job = j.id))"
        )
        == 0,
        "a queued job with an attempt or a slot",
    )
    ok(
        r.value(
            "SELECT count(*) FROM jobs j WHERE j.state = 'starting' AND NOT (j.current_attempt > 0 AND EXISTS (SELECT 1 FROM attempts a WHERE a.job = j.id"
            " AND a.n = j.current_attempt AND a.outcome IS NULL) AND EXISTS (SELECT 1 FROM slots s WHERE s.job = j.id AND s.attempt_n = j.current_attempt))"
        )
        == 0,
        "a starting job without its attempt row and slot together",
    )
    ok(
        r.value(
            "SELECT count(*) FROM jobs j WHERE j.state = 'succeeded' AND NOT (j.result IS NOT NULL AND j.current_attempt > 0 AND EXISTS (SELECT 1 FROM attempts a"
            " WHERE a.job = j.id AND a.n = j.current_attempt AND a.outcome IS NOT NULL) AND NOT EXISTS (SELECT 1 FROM slots s WHERE s.job = j.id))"
        )
        == 0,
        "a succeeded job without a settled attempt or with a slot left",
    )
    slots = {(s["resource"], s["job"], s["attempt_n"]) for s in r.rows("SELECT * FROM slots")}
    ok(all(jobs.get(j) == "starting" for _, j, _ in slots), f"a slot held by a job that is not starting: {sorted(slots)[:3]}")
    to_settle = {(j["id"], j["current_attempt"]) for j in r.rows("SELECT id, current_attempt FROM jobs WHERE state = 'starting'")}
    st = res["startup"]
    ok({(x["id"], x["attempt"]) for x in st["to_settle"]} == to_settle, f"the start should find exactly the jobs to settle ({len(to_settle)}), found {len(st['to_settle'])}")
    ok({(x["resource"], x["job"], x["attempt_n"]) for x in st["slots"]} == slots, f"the start should find the {len(slots)} slots, found {len(st['slots'])}")
    ok(st["unfinished"] == sum(1 for s in jobs.values() if s in ("queued", "starting")), f"unfinished {st['unfinished']} for {len(jobs)} jobs")
    return len(res["announced"])


class Skip(Exception):
    pass


def inside_full_disk(mnt):
    """Runs inside the namespace: a small tmpfs, filled by admissions."""
    try:
        return inside_full_disk_(mnt)
    except Exception as e:  # reported to the outer run, which turns it into a FAIL
        print(json.dumps({"error": f"the run inside the namespace crashed: {type(e).__name__}: {str(e)[:200]}"}))


def inside_full_disk_(mnt):
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=3M", "tmpfs", mnt], check=True)
    folder = os.path.join(mnt, "data")
    os.makedirs(folder)
    log = os.path.join(os.path.dirname(mnt.rstrip("/")), "full.log")
    drive = Drive(folder, log_path=log)
    accepted, error, reader = [], None, None
    for i in range(3000):
        a = admit(drive, f"f{i}")
        if not a.get("ok"):
            error = a.get("code")
            break
        if reader is None:
            reader = Reader(folder)  # one reader for the whole loop
        if not reader.value("SELECT 1 FROM jobs WHERE id=?", (a["id"],)):
            error = "answer_without_job"  # a write the caller was told of that is not in the file
            break
        accepted.append(a["id"])
        c = apply_cmd(drive, reader, a["id"], "cancel")
        if not c.get("ok"):
            error = c.get("code")
            break
    jobs = {j["id"] for j in reader.rows("SELECT id FROM jobs")}
    unfinished = reader.value(f"SELECT count(*) FROM jobs WHERE state IN ({','.join('?' * len(ACTIVE))})", ACTIVE)
    half = reader.value("SELECT count(*) FROM jobs j WHERE NOT EXISTS (SELECT 1 FROM news n WHERE n.job = j.id) OR NOT EXISTS (SELECT 1 FROM order_keys k WHERE k.job = j.id)")
    quick = reader.value("PRAGMA quick_check")
    subprocess.run(["mount", "-o", "remount,size=64M", "tmpfs", mnt], check=True)
    t0, after_answer = time.monotonic(), None
    while time.monotonic() - t0 < 75:  # 4.6: the service may recheck writes only every 60 s
        after_answer = admit(drive, "after")
        if after_answer.get("ok"):
            break
        time.sleep(1)
    after = drive.cmd(cmd="counters")
    drive.close()
    print(
        json.dumps(
            {
                "error": error,
                "accepted": len(accepted),
                "jobs": len(jobs),
                "half": half,
                "missing": [j for j in accepted if j not in jobs][:3],
                "quick": quick,
                "unfinished": unfinished,
                "after": after,
                "after_ok": bool(after_answer and after_answer.get("ok")),
                "log_bytes": os.path.getsize(log),
            }
        )
    )


@row("a full disk refuses admissions and recovers")
def full_disk():
    if subprocess.run(["unshare", "-rm", "--propagation", "private", "true"], capture_output=True, timeout=30).returncode != 0:
        raise Skip("this machine does not give an unprivileged user namespace with mounts (unshare -rm)")
    d = scratch("full-disk")
    mnt = os.path.join(d, "mnt")
    os.makedirs(mnt)
    run = subprocess.run(["unshare", "-rm", "--propagation", "private", sys.executable, str(Path(__file__).resolve()), "--inside", "full_disk", mnt], capture_output=True, text=True, timeout=240)
    ok(run.returncode == 0 and run.stdout.strip().startswith("{"), f"the run inside the namespace failed: {run.stderr[-300:]}")
    res = json.loads(run.stdout.strip().splitlines()[-1])
    ok(res["error"] == "disk_full", f"expected the write on the full disk to answer disk_full, got {res['error']}")
    ok(res["accepted"] > 0, "no admission went through before the disk filled")
    ok(not res["missing"], f"jobs the caller was told of that are not in the file: {res['missing']}")
    ok(res["half"] == 0 and res["jobs"] == res["accepted"], f"{res['half']} jobs only half accepted, {res['jobs']} jobs for {res['accepted']} accepted")
    ok(res["quick"] == "ok", f"quick_check says {res['quick']}")
    ok(res["after_ok"] and res["after"].get("ok") and res["after"]["unfinished"] == res["unfinished"] + 1, f"after space returned the store should admit again: {res['after']}")
    ok(res["log_bytes"] < 2_000_000, f"store-drive wrote {res['log_bytes']} bytes of log while the disk was full")
    return f"full disk after {res['accepted']} admissions: disk_full to the caller, nothing half accepted, writes work again when space returns"


@row("a busy lock is waited out, then refused")
def lock_busy_timeout():
    d = scratch("lock")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    for tag in ("a", "b"):
        admit(drive, tag)
    holder = sqlite3.connect(os.path.join(folder, "queue.db"), isolation_level=None, check_same_thread=False)

    def hold(seconds):
        threading.Thread(target=lambda: (holder.execute("BEGIN EXCLUSIVE"), time.sleep(seconds), holder.execute("COMMIT")), daemon=True).start()
        end = time.monotonic() + 10
        while not holder.in_transaction and time.monotonic() < end:  # the lock is held before the admission is sent
            time.sleep(0.01)
        ok(holder.in_transaction, "the second connection could not take the lock")

    hold(0.4)
    waited = admit(drive, "short")
    ok(waited.get("ok") and waited.get("id"), f"a lock shorter than the busy timeout should be waited out, got {waited}")
    hold(3.5)
    t0 = time.monotonic()
    busy = admit(drive, "long")
    took = time.monotonic() - t0
    ok(busy.get("ok") is False and busy.get("code") == "busy", f"a lock past the busy timeout should answer busy, got {busy}")
    ok(0.7 <= took <= 20, f"the busy answer should come after the 1 s busy timeout and while the 3.5 s lock stands, got {took:.2f}s")
    ok(r.value("SELECT count(*) FROM jobs") == 3 and r.value("SELECT count(*) FROM order_keys WHERE key='k-long'") == 0, "the refused admission left a job or a key behind")
    ok(drive.cmd(cmd="counters").get("ok"), "reads should still answer while another program holds the lock")
    end = time.monotonic() + 15
    while holder.in_transaction and time.monotonic() < end:
        time.sleep(0.05)
    late = admit(drive, "long")
    ok(late.get("ok") and drive.cmd(cmd="counters")["unfinished"] == 4, f"after the lock went the admission should go through: {late}")
    drive.close()
    return "a lock held 0.4 s is waited out; one held past 1 s answers busy with nothing written; then admissions go through"


@row("two admissions of one key race to one job")
def race_same_key():
    d = scratch("race")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    for i in range(10):
        key = f"race-{i}"
        body = new_order(f"race{i}", f"m-race{i}")
        same = drive.cmd(cmd="race", key=key, order=body)
        answers = same.get("answers") or []
        ok(len(answers) == 2 and all(isinstance(a, dict) for a in answers), f"race should answer two admissions, got {same}")
        ok(
            all(a.get("ok") for a in answers) and answers[0]["id"] == answers[1]["id"] and sorted(a["again"] for a in answers) == [False, True],
            f"two admissions of one key and body should give one job and its stored answer: {same}",
        )
        ok(
            r.value("SELECT count(*) FROM order_keys WHERE key=?", (key,)) == 1 and r.value("SELECT count(*) FROM jobs WHERE match_key=?", (body["match_key"],)) == 1,
            f"expected one order key and one job for {key}",
        )
        other = drive.cmd(cmd="race", key=f"race-b{i}", order=body, order2=dict(body, title="Another title"))
        answers = other.get("answers") or []
        ok(
            sorted(a.get("ok") for a in answers) == [False, True] and next(a for a in answers if not a.get("ok")).get("code") == "idempotency_conflict",
            f"two admissions of one key and different bodies should give one job and one conflict: {other}",
        )
        ok(r.value("SELECT count(*) FROM order_keys WHERE key=?", (f"race-b{i}",)) == 1, "the conflicting body made a second key")
    # the same by sequence: the stored answer, nothing written; another body, a conflict, nothing written
    body, key = new_order("idem", "m-idem"), "k-idem"
    first = drive.cmd(cmd="admit", key=key, order=body)
    before, totals = r.snap(first["id"]), r.value("SELECT count(*) FROM jobs")
    check_timer(before["job"]["age_deadline"], 3600, (time.time(),), "admission", "age_deadline of a new job")
    ok(abs(parse_stamp(before["job"]["admitted_at"]) - time.time()) <= 5, f"admitted_at should be now, got {before['job']['admitted_at']!r}")
    same = drive.cmd(cmd="admit", key=key, order=body)
    ok(
        same.get("ok") and same.get("id") == first["id"] and same.get("again") is True and r.snap(first["id"]) == before and r.value("SELECT count(*) FROM jobs") == totals,
        f"the same key and body should answer the stored answer and write nothing: {same}",
    )
    other = drive.cmd(cmd="admit", key=key, order=dict(body, device="demo-tablet", request=dict(body["request"], label="x")))
    ok(
        other.get("ok") is False
        and other.get("code") == "idempotency_conflict"
        and r.snap(first["id"]) == before
        and r.value("SELECT count(*) FROM jobs") == totals
        and r.value("SELECT count(*) FROM order_keys WHERE key=?", (key,)) == 1,
        f"the same key with another body should be refused idempotency_conflict with nothing written: {other}",
    )
    drive.close()
    return "two admissions of one key at the same time: one job, both told of it; two bodies: one job, one conflict; by sequence the stored answer, or a conflict"


@row("a full queue refuses new jobs and retries")
def queue_full():
    d = scratch("queue-full")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    doomed = admit(drive, "doomed")["id"]
    ok(apply_cmd(drive, r, doomed, "start", {"resource": "gpu0"}).get("ok") and apply_cmd(drive, r, doomed, "exit_fatal").get("state") == "failed", "the job to retry should fail")
    first = None
    for i in range(32):
        a = admit(drive, f"j{i}")
        ok(a.get("ok"), f"admission {i} of 32 refused: {a}")
        first = first or a["id"]
    full = admit(drive, "j32")
    ok(full.get("ok") is False and full.get("code") == "queue_full", f"the 33rd unfinished job should be refused queue_full, got {full}")
    ok(r.value("SELECT count(*) FROM jobs") == 33, "a refused admission left a job")
    retry = apply_cmd(drive, r, doomed, "user_retry")
    ok(retry.get("ok") is False and retry.get("code") == "queue_full" and r.value("SELECT count(*) FROM jobs") == 33, f"a user retry while the queue is full should be refused queue_full, got {retry}")
    merged = admit(drive, "merge", key="k-merge", match_key="m-j0")
    ok(merged.get("ok") and merged.get("merged") is True and merged["id"] == first, f"a merge into a waiting job is still taken: {merged}")
    ok(apply_cmd(drive, r, r.value("SELECT id FROM jobs WHERE match_key='m-j1'"), "cancel").get("state") == "cancelled", "cancel on the second job should end it")
    again = apply_cmd(drive, r, doomed, "user_retry")
    ok(again.get("ok") and again.get("retry_of") == doomed, f"after one job ended the user retry should go through: {again}")
    ok(drive.cmd(cmd="counters")["unfinished"] == 32, "the retry should take the freed place")
    drive.close()
    return "32 unfinished jobs fill the queue: the 33rd admission and a user retry are refused queue_full; a merge is still taken; an ended job frees a place"


GET_FIELDS = (
    "id",
    "seq",
    "order_no",
    "kind",
    "state",
    "title",
    "device",
    "strict",
    "revision",
    "gpu",
    "request",
    "result",
    "result_state",
    "last_code",
    "never_ran",
    "admitted_at",
    "ended_at",
    "told_at",
    "retry_of",
    "replaced_by",
)


def truthy(v):
    return v is True or v == 1


@row("get and list show the file")
def get_and_list():
    d = scratch("get-list")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    a = admit(drive, "a")["id"]
    b = admit(drive, "b")["id"]
    c = admit(drive, "c")["id"]
    later = admit(drive, "later", kind="later", gpu=1)["id"]
    n = r.value("SELECT count(*) FROM jobs")
    merged = drive.cmd(cmd="admit", key="k-a-merge", order=dict(new_order("a2", "m-a", (), device="demo-tablet"), request={"label": "again"}))
    ok(
        merged.get("ok")
        and merged.get("merged") is True
        and merged["id"] == a
        and r.one("SELECT order_no FROM jobs WHERE id=?", (a,))["order_no"] == n + 1
        and r.one("SELECT device FROM jobs WHERE id=?", (a,))["device"] == "demo-tablet",
        f"a merge should take the next order number and the new device: {merged}",
    )
    for event, args in (
        ("start", {"resource": "gpu0"}),
        ("exit_proposal", {"effects": PROPOSAL + [dict(PROPOSAL[0], n=2)]}),
        ("approve", {"effect": 1, "payload_hash": HASH, "payload": True}),
        ("start", {"resource": "cpu1"}),
        ("exit_retryable", None),
        ("retry_due", None),
        ("start", {"resource": "cpu1"}),
    ):
        ok(apply_cmd(drive, r, c, event, args).get("ok"), f"{event} on the way of job c failed")
    listed = drive.cmd(cmd="list")
    ok(
        [j["id"] for j in listed.get("jobs", [])] == [a, b, c, later] and all({"id", "seq", "order_no", "kind", "state", "title", "device", "strict"} <= set(j) for j in listed.get("jobs", [])),
        f"list should give every job once in seq order (not order_no) with the summary columns: {listed}",
    )
    strict = {j["id"]: j["strict"] for j in listed["jobs"]}
    ok(truthy(strict[later]) and not truthy(strict[a]) and not truthy(strict[c]), f"strict is 0 for podcast and 1 for a kind the table of section 1 does not list: {strict}")
    got = drive.cmd(cmd="get", id=c)
    job, row = got.get("job") or {}, r.one("SELECT * FROM jobs WHERE id=?", (c,))
    ok(got.get("ok") and set(GET_FIELDS) <= set(job), f"get should show the job as 9.2 does: {str(got)[:300]}")
    for k in GET_FIELDS:
        ok((truthy(job[k]) == truthy(row[k])) if k == "strict" else canon(job[k]) == canon(row[k]), f"get: job {k}: file {row[k]!r}, answer {job[k]!r}")
    atts = r.rows("SELECT * FROM attempts WHERE job=? ORDER BY n", (c,))
    ok([x["n"] for x in job["attempts"]] == [x["n"] for x in atts] == [1, 2, 3], f"attempts by number: {job.get('attempts')} file {atts}")
    for x, att in zip(job["attempts"], atts):
        ok(all(canon(x.get(k)) == canon(att[k]) for k in ("n", "kind", "effect_n", "outcome", "result", "receipt")), f"attempt {att['n']} shown wrong: {x}")
    effs = r.rows("SELECT * FROM effects WHERE job=? ORDER BY n", (c,))
    ok([x["n"] for x in job["effects"]] == [x["n"] for x in effs] == [1, 2], f"effects by number: {job.get('effects')} file {effs}")
    for x, eff in zip(job["effects"], effs):
        ok(
            all((truthy(x.get(k)) == truthy(eff[k])) if k == "keyed" else x.get(k) == eff[k] for k in ("n", "state", "receiver", "keyed", "payload_hash", "resolved")),
            f"effect {eff['n']} shown wrong: {x}",
        )
    ok(drive.cmd(cmd="get", id="q-none").get("code") == "not_found", "get of an unknown job should answer not_found")
    drive.close()
    return "get shows the job, its attempts and its effects as 9.2 does, by number; list gives every job once in seq order after a merge"


@row("counters come from the file")
def counters_from_file():
    d = scratch("counters")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    ids = [admit(drive, f"c{i}")["id"] for i in range(3)]

    def same(note):
        got, want = drive.cmd(cmd="counters"), r.counters()
        ok(got.get("ok") and {k: got.get(k) for k in want} == want, f"counters {note}: store says {got}, the file says {want}")

    same("after three admissions")
    ok(r.counters() == {"latest_seq": 3, "order_no": 3, "gap_seq": 0, "unfinished": 3}, f"counters after three admissions: {r.counters()}")
    apply_cmd(drive, r, ids[0], "start", {"resource": "gpu0"})
    same("after a start")
    apply_cmd(drive, r, ids[0], "exit_ok")
    same("after a success")
    ok(r.counters()["unfinished"] == 2 and r.counters()["latest_seq"] == 5, f"counters after a success: {r.counters()}")
    admit(drive, "d")
    same("after a fourth admission")
    newest = r.value("SELECT id FROM jobs WHERE match_key='m-d'")
    r.con.execute("DELETE FROM news WHERE job IN (?, ?)", (ids[0], newest))  # news goes after 24 h (9.4); the high-water stays
    ok(r.value("SELECT COALESCE(MAX(seq), 0) FROM news") == 3 and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") == 6, "the fixture should leave the greatest seq below the high-water")
    same("after the newest news rows were pruned")
    ok(r.counters()["latest_seq"] == 6, "latest_seq is the sqlite_sequence high-water, not the greatest seq left")
    drive.cmd(cmd="admit", key="k-merge", order=new_order("e", "m-c1", (), device="demo-tablet"))
    same("after a merge")
    ok(
        apply_cmd(drive, r, ids[1], "start", {"resource": "gpu0"}).get("ok")
        and apply_cmd(drive, r, ids[1], "exit_fatal").get("state") == "failed"
        and apply_cmd(drive, r, ids[1], "user_retry").get("ok"),
        "the way to a user retry failed",
    )
    same("after a user retry")
    drive.close()
    return "counters come from the file: latest_seq (the sqlite_sequence high-water), order_no, gap_seq, unfinished after every change"


@row("a second start finds the same order")
def second_start_finds_same():
    d = scratch("second-start")
    folder = os.path.join(d, "data")
    drive = Drive(folder)
    r = Reader(folder)
    admit(drive, "q")
    path(drive, r, "awaiting_user")  # these free their GPU slot on the way
    path(drive, r, "retry_wait")
    cancelling = path(drive, r, "cancelling", "eff_cancelling")[0]  # then holds a CPU slot with an effect attempt
    starting = path(drive, r, "starting")[0]  # work on GPU 0
    running = path(drive, r, "running", kind="later", gpu=1)[0]  # a kind on GPU 1
    st = drive.cmd(cmd="startup")
    ok(st.get("ok") and st.get("unfinished") == 6, f"expected 6 unfinished jobs, got {st}")
    ok(
        sorted((x["id"], x["attempt"], x["state"]) for x in st.get("to_settle", [])) == sorted([(starting, 1, "starting"), (running, 1, "running"), (cancelling, 2, "cancelling")]),
        f"the start should find the three jobs whose current attempt has no outcome, got {st.get('to_settle')}",
    )
    held = sorted((x["resource"], x["job"], x["attempt_n"]) for x in st.get("slots", []))
    ok({(x[1], x[2]) for x in held} == {(starting, 1), (running, 1), (cancelling, 2)} and held == sorted(held) and len({x[0] for x in held}) == 3, f"slots: {st.get('slots')}")
    drive.close()
    again = Drive(folder)
    st2 = again.opened.get("startup") or {}
    ok(st2.get("to_settle") == st["to_settle"] and st2.get("slots") == st["slots"] and st2.get("unfinished") == 6, f"a second start should find the same: {st2}")
    again.close()
    return "the start finds the jobs to settle, the slots and the unfinished count from the database alone"


def version_one_file(tag):
    folder = os.path.join(scratch(tag), "data")
    meta = {"boot_id": BOOT, "example": os.urandom(16).hex()}
    with closing(sqlite3.connect(os.path.join(folder, "queue.db"))) as con:
        con.execute("PRAGMA journal_mode=WAL")
        con.execute("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        con.executemany("INSERT INTO meta VALUES (?, ?)", meta.items())
        con.execute("PRAGMA user_version=1")
        con.commit()
    return folder, meta


@row("T21")
def migrate_version_one():
    folder, original = version_one_file("migration")
    with closing(Drive(folder)) as drive:
        counters = drive.cmd(cmd="counters")
    with closing(Reader(folder)) as reader:
        check_schema(reader)
        meta = dict(reader.con.execute("SELECT key, value FROM meta"))
        expected = dict(original, order_no="0", gap_seq="0")
        ok(expected.items() <= meta.items(), f"expected metadata {expected} after migration, got {meta}")
        zero = {"latest_seq": 0, "order_no": 0, "gap_seq": 0, "unfinished": 0}
        ok(counters.get("ok") is True and zero.items() <= counters.items() and reader.counters() == zero, f"expected zero counters after migration, got {counters} and {reader.counters()}")
        with closing(Drive(folder)) as again:
            ctx = fresh_job(again, reader)
            answer, before, after, nows = raise_event(again, reader, ctx["id"], "cancel", {})
            check_outcome(answer, before, after, "cancel", {}, {"state": "cancelled"}, {}, "post-migration cancel", reader, ctx, nows)
    return "v1 meta preserved in v2, counters seeded to zero, admission and cancellation committed after reopening"


@row("T22")
def one_pre_migration_backup():
    folder, original = version_one_file("migration-backup")
    first = None
    for start in (1, 2):
        ok(Drive(folder).close() == 0, f"start {start}: store-drive did not close cleanly")
        with closing(Reader(folder)) as reader:
            ok(reader.value("PRAGMA user_version") == 2, f"start {start}: live database is not v2")
        files = list((Path(folder) / "backups").iterdir())
        ok(len(files) == 1 and re.fullmatch(r"pre-migration-\d{8}-\d{6}(-\d+)?\.db", files[0].name), f"start {start}: expected one pre-migration backup, got {files}")
        backup = files[0]
        stat = backup.stat()
        identity = (backup.name, stat.st_ino, stat.st_mtime_ns)
        if start == 1:
            first = identity
        else:
            ok(identity == first, f"second start replaced or rewrote the backup: {first} -> {identity}")
        # Read the published file alone, without recovering a WAL or creating sidecars.
        with closing(sqlite3.connect(backup.as_uri() + "?mode=ro&immutable=1", uri=True)) as con:
            ok(con.execute("PRAGMA quick_check").fetchone()[0] == "ok", f"start {start}: damaged backup")
            ok(con.execute("PRAGMA user_version").fetchone()[0] == 1 and table_columns(con) == {"meta": {"key", "value"}}, f"start {start}: backup is not the v1 meta-only database")
            ok(dict(con.execute("SELECT key, value FROM meta")) == original, f"start {start}: backup lost or changed the original metadata")
    return "one intact pre-migration v1 backup and a v2 live file; a second start neither added nor rewrote a backup"


def main(argv):
    if argv and argv[0] == "--inside":
        return inside_full_disk(argv[2])
    if not os.environ.get("QUEUE_BIN") or not os.environ.get("STORE_DRIVE"):
        print("QUEUE_BIN and STORE_DRIVE are required", file=sys.stderr)
        return 2
    wanted = argv or sorted(ROWS)
    unknown = [w for w in wanted if w not in ROWS]
    if unknown:
        print(f"unknown rows: {unknown}")
        return 2
    lines, failed = {}, False
    with concurrent.futures.ThreadPoolExecutor(min(8, len(wanted))) as pool:
        for name, result in zip(wanted, pool.map(lambda n: run_row(n), wanted)):
            lines[name] = result
    for name in wanted:
        status, text = lines[name]
        failed |= status == "FAIL"
        print(f"{status} {name}: {text}")
    print(f"{sum(1 for s, _ in lines.values() if s == 'FAIL')} failed, {sum(1 for s, _ in lines.values() if s == 'PASS')} passed, {sum(1 for s, _ in lines.values() if s == 'SKIP')} skipped")
    return 1 if failed else 0


def run_row(name):
    t0 = time.monotonic()
    try:
        return "PASS", f"{ROWS[name]()} ({time.monotonic() - t0:.1f}s)"
    except Skip as e:
        return "SKIP", str(e)
    except Fail as e:
        return "FAIL", str(e)
    except Exception as e:  # a crash of a row is a failure of the row, never of the run
        return "FAIL", f"{type(e).__name__}: {e} @ {traceback.format_exc().splitlines()[-3][:160]}"


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
