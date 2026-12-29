"""The world tries itself (``check.py --selftest``): nothing gets out, the made-up clock and certificates are heard, made-up programs
write down what was done to them, WebSocket, SSE and mail answer, a database is read by its rows."""

import json
import os
import signal
import smtplib
import socket
import sqlite3
import ssl
import stat
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request
from email.message import EmailMessage
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from judge import PYTHON, compare, journal_requests, kept_outcome, load, mail_requests, write_kept  # noqa: E402
from outside import Outside, authority  # noqa: E402
from side import left_behind  # noqa: E402
from world import OUTSIDE  # noqa: E402

said = []


def row(name, holds, measured=""):
    said.append(holds)
    print("ok  " if holds else "NOT ", name, measured)


def refused(family, kind, address):
    """Whether a line to ``address`` cannot be had."""
    with socket.socket(family, kind) as line:
        line.settimeout(3)
        try:
            line.connect(address)
            if kind == socket.SOCK_DGRAM:
                line.send(b"x")
        except OSError:
            return True
        return False


def sealed(tree, real_home):
    links = {one.split(":")[0].strip() for one in Path("/proc/net/dev").read_text().splitlines()[2:]}
    row("nothing but lo", links == {"lo"})
    for address in [("1.1.1.1", 443), ("140.82.112.3", 443), ("192.168.0.1", 80), ("100.100.100.100", 53)]:
        row(f"no TCP to {address[0]}", refused(socket.AF_INET, socket.SOCK_STREAM, address))
    row("no datagram out", refused(socket.AF_INET, socket.SOCK_DGRAM, ("8.8.8.8", 53)))
    row("no IPv6 out", refused(socket.AF_INET6, socket.SOCK_STREAM, ("2606:4700:4700::1111", 443)))
    for path in ("/run/systemd/resolve/io.systemd.Resolve", "/run/dbus/system_bus_socket", "/var/run/docker.sock", "/run/nscd/socket"):
        row(f"no socket {path}", refused(socket.AF_UNIX, socket.SOCK_STREAM, path))
    sockets = [os.path.join(folder, name) for top in ("/run", "/root") for folder, _, files in os.walk(top) for name in files if stat.S_ISSOCK(os.lstat(os.path.join(folder, name)).st_mode)]
    row("no socket in /run and /root", not sockets, str(sockets[:3]))
    for hidden in (".config", ".ssh", ".local/state", ".local/share/velody"):
        at = real_home / hidden
        row(f"nothing of ~/{hidden}", at.is_relative_to(tree) or tree.is_relative_to(at) or not at.exists() or not any(at.iterdir()))
    seen = [one for one in Path("/home").iterdir() if not tree.is_relative_to(one)] if Path("/home").is_dir() else []
    row("of /home only the way to the tree", not seen, str(seen))
    caps = next(line.split()[1] for line in Path("/proc/self/status").read_text().splitlines() if line.startswith("CapEff"))
    row("no capability", int(caps, 16) == 0)
    row("nothing can be mounted away", subprocess.run(["/usr/bin/umount", "/run"], stdin=subprocess.DEVNULL, capture_output=True, timeout=10).returncode != 0)


def clock(room):
    face = room / "clock-face"
    face.write_bytes(bytes(16))
    env = {**os.environ, "LD_PRELOAD": str(room / "clock.so"), "VELODY_WORLD_CLOCK": str(face)}
    for wall, steady in ((3 * 86400, 7200), (-3 * 86400, -100)):
        face.write_bytes(struct.pack("qq", wall * 10**9, steady * 10**9))
        for command in ([PYTHON, str(HERE / "probes/clock.py")], [str(room / "clockrs")]):
            told = json.loads(subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=30, check=True).stdout)
            off = told["read"]["time"] - time.time()
            who = Path(command[0]).name
            row(f"{who}: wall clock moved by {wall} s", abs(off - wall) < 5, f"(read {off:+.0f} s)")
            row(f"{who}: every wait of 0.2 s takes that", all(0.1 <= w <= 0.6 for w in told["waits"].values()), json.dumps(told["waits"]))
    for name, code in (("sleep", "import time; time.sleep(60)"), ("event", "import threading; threading.Event().wait(60)"), ("asyncio", "import asyncio; asyncio.run(asyncio.sleep(60))")):
        face.write_bytes(bytes(16))
        sleeper = subprocess.Popen([PYTHON, "-c", code], env=env, stdin=subprocess.DEVNULL)
        time.sleep(0.5)
        with face.open("r+b") as moving:
            moving.write(struct.pack("qq", 61 * 10**9, 61 * 10**9))
        os.kill(sleeper.pid, signal.SIGRTMIN + 5)
        try:
            row(f"a jump ends a {name} of 60 s", sleeper.wait(5) == 0)
        except subprocess.TimeoutExpired:
            row(f"a jump ends a {name} of 60 s", False)
            sleeper.kill()


def web(outside, trusting):
    outside.set(
        [
            {"host": "a.example", "path": "/x", "json": {"a": 1}, "times": 1},
            {"host": "127.0.0.1:8100", "method": "POST", "path": "/v1", "sse": [{"data": {"n": 1}}, {"data": "[DONE]"}]},
            {"host": "ws.example", "path": "/w", "ws": [{"recv": 1}, {"send": {"yes": 1}}, {"close": 1000}]},
        ]
    )
    with urllib.request.urlopen("https://a.example/x", timeout=5, context=trusting) as answer:
        row("https by the run's authority alone", json.load(answer) == {"a": 1})
    try:
        urllib.request.urlopen("https://a.example/x", timeout=5, context=ssl.create_default_context())
        row("the machine's authorities refuse it", False)
    except urllib.error.URLError as error:
        row("the machine's authorities refuse it", isinstance(error.reason, ssl.SSLError))
    with urllib.request.urlopen("http://127.0.0.1:8100/v1", data=b"{}", timeout=5) as answer:
        row("SSE", answer.read() == b'data: {"n": 1}\n\ndata: [DONE]\n\n')
    try:
        urllib.request.urlopen("http://a.example/x", timeout=5)
        row("what nobody expected is refused", False)
    except urllib.error.HTTPError as error:
        row("what nobody expected is refused", error.code == 599)
    with trusting.wrap_socket(socket.create_connection(("ws.example", 443), 5), server_hostname="ws.example") as line:
        line.sendall(b"GET /w HTTP/1.1\r\nHost: ws.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n")
        line.sendall(b"\x81\x82\0\0\0\0hi")
        heard = b""
        while not heard.endswith(b"\x88\x02\x03\xe8"):
            more = line.recv(4096)
            if not more:
                break
            heard += more
        line.sendall(b"\x88\x80\0\0\0\0")
    row("WebSocket", b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo=" in heard and b'{"yes": 1}' in heard)
    records = outside.settle()
    hosts = [r["host"] for r in records]
    row(
        "every request is written down, a refused certificate and the unexpected one too",
        hosts == ["a.example", "?", "127.0.0.1:8100", "a.example", "ws.example"] and records[1]["unexpected"] and records[3]["unexpected"] and records[4]["frames"][0]["data"] == "hi",
        str(hosts),
    )


def mail(outside, trusting):
    letter = EmailMessage()
    letter["From"], letter["To"], letter["Subject"] = "me@a.example", "you@b.example, no@b.example", "안녕"
    letter.set_content("한 줄\n.점으로 시작하는 줄\n")
    letter.add_attachment(b"\x00\x01", maintype="application", subtype="octet-stream", filename="두.bin")
    outside.set([{"method": "SMTP", "host": "mail.example", "refuse": {"no@b.example": 550}, "times": 1}, {"method": "SMTP", "host": "mail.example", "auth": 535}])
    with smtplib.SMTP("mail.example", 587, timeout=5) as server:
        server.starttls(context=trusting)
        server.login("me@a.example", "made-up")
        turned_away = server.send_message(letter)
    row("mail: one recipient is refused, the others get it", list(turned_away) == ["no@b.example"], str(turned_away))
    try:
        with smtplib.SMTP("mail.example", 587, timeout=5) as server:
            server.starttls(context=trusting)
            server.login("me@a.example", "wrong")
        row("mail: a wrong password is refused", False)
    except smtplib.SMTPAuthenticationError as error:
        row("mail: a wrong password is refused", error.smtp_code == 535)
    first = outside.settle()[0]
    words, read = first["body"][:-2], first["body"][-2]
    row(
        "mail: the commands are written down",
        first["host"] == "mail.example" and words == ["EHLO", "STARTTLS", "EHLO", "AUTH me@a.example made-up", "MAIL me@a.example", "RCPT you@b.example", "RCPT no@b.example", "DATA"],
        str(words),
    )
    row(
        "mail: the letter is written down as read",
        read["subject"] == "안녕" and read["parts"][0]["content"] == "한 줄\n.점으로 시작하는 줄\n" and read["parts"][1]["filename"] == "두.bin",
        json.dumps(read, ensure_ascii=False)[:200],
    )


def names_and_order(outside):
    outside.set([], {"Rebind.example": ["93.184.215.14", "127.0.0.1"]})
    turns = [socket.getaddrinfo(name, 80, socket.AF_INET)[0][4][0] for name in ("rebind.example",) * 3 + ("other.example",)]
    row("a name of a case answers in turn, the others as ever", turns == [OUTSIDE, "127.0.0.1", "127.0.0.1", OUTSIDE], str(turns))
    outside.settle()
    one, other = ({"host": "h", "method": "GET", "path": path, "body": "", "headers": []} for path in ("/1", "/2"))
    sides = [{"results": [], "requests": order, "programs": [], "files": {}, "took": []} for order in ([one, other], [other, one])]
    row("requests in another order differ, unless the case says unordered", bool(compare(sides[0], sides[1])) and not compare(sides[0], sides[1], True))

    outside.set([], away=[8100])
    gone = refused(socket.AF_INET, socket.SOCK_STREAM, ("127.0.0.1", 8100))
    outside.set([])
    row("a port that is away refuses, and listens again in the next case", gone and not refused(socket.AF_INET, socket.SOCK_STREAM, ("127.0.0.1", 8100)))
    outside.settle()


def space_snapshots(room):
    def outcome(forms):
        scene = {"forms": forms, "story": "rain" * 1000}
        result = {"got": {"steps": [[scene]], "again": [scene]}}
        return kept_outcome("space", {"results": [result], "requests": [], "programs": [], "files": {}, "took": [0.1]})

    forms = [["tree", {"x": 1}], ["boat", {"x": 2}]]
    at = room / "space.jsonl"
    write_kept(at, [{"name": "chain", "call": "space.chain", "want": outcome(forms)}])
    kept = load(at)[0]["want"]
    row("a large scene survives a compact round trip", at.stat().st_size < 1000 and not compare(kept, outcome(forms)))
    row("another stacking order differs", bool(compare(kept, outcome(forms[::-1]))))
    row("a single coordinate differs", bool(compare(kept, outcome([forms[0], ["boat", {"x": 3}]]))))
    try:
        write_kept(at, [{"name": "large", "args": ["비" * 140_000], "want": kept}])
    except ValueError as error:
        refused_large = "not written" in str(error)
    else:
        refused_large = False
    row("an oversized UTF-8 file leaves the previous cases intact", refused_large and load(at)[0]["name"] == "chain")


def database():
    home = Path(os.environ["HOME"])
    db = sqlite3.connect(home / "kept.db")
    db.execute("PRAGMA journal_mode=wal")
    db.execute("CREATE TABLE t (a, b)")
    db.executemany("INSERT INTO t VALUES (?, ?)", [(2, "나"), (1, b"\xff")])
    db.commit()
    found = left_behind(home)  # while the rows still lie beside the file
    db.close()
    want = {"kept.db": {"sqlite": {"t": {"columns": ["a", "b"], "rows": ['[1, {"blob": "ff"}]', '[2, "나"]']}}}}
    row("a database is read by its rows, sorted", found == want, json.dumps(found, ensure_ascii=False)[:200])


def programs(room):
    bin_dir = room / "bin"
    (bin_dir / "log").mkdir(parents=True)
    for name in ("gh", "ssh"):
        (bin_dir / name).symlink_to(HERE / "fakes.py")
    (bin_dir / "table.json").write_text(json.dumps([{"program": "gh", "argv_has": ["pr"], "stdout": "none\n", "exit": 3}, {"program": "ssh", "how": "silent"}]))
    env = {"PATH": f"{bin_dir}:/usr/bin", "HOME": os.environ["HOME"], "TOKEN_OF_SOME": "kept out"}
    done = subprocess.run(["gh", "pr", "list"], env=env, input=b"words in", capture_output=True, timeout=10)
    row("a made-up program answers as its table says", (done.returncode, done.stdout) == (3, b"none\n"))
    silent = subprocess.Popen(["ssh", "host"], env=env, stdin=subprocess.DEVNULL)
    time.sleep(0.5)
    silent.terminate()
    silent.wait(5)
    other = subprocess.run(["gh", "auth"], env=env, capture_output=True, timeout=10, stdin=subprocess.DEVNULL)
    first, second, third = (json.loads(one.read_text()) for one in sorted((bin_dir / "log").glob("*.json")))
    row(
        "argv, names of the environment and stdin are written down",
        first["argv"] == ["pr", "list"] and first["stdin"] == "words in" and "TOKEN_OF_SOME" in first["env"] and "kept out" not in json.dumps(first),
    )
    row("how it was ended is written down", second["end"] == "SIGTERM")
    row("a start nobody expected fails", other.returncode == 97 and third["unexpected"])


def journal_evidence():
    asked = {"calls": [{"call": "growth.journal", "args": ["example"]}], "programs": [{"program": "journalctl", "stdout": "first\n", "exit": 1}]}
    argv = ["--user", "-u", "example.service", "--since", "yesterday", "-o", "cat", "--no-pager"]
    program = {"program": "journalctl", "argv": argv, "stdin": "", "running": False, "end": "exit 1"}
    logged = {"requests": [], "results": [{"got": ["first"]}], "programs": [program]}
    row("a nonzero exit can still return the journal", journal_requests(asked, logged) == 1)
    for why, fault in [("missing", []), ("duplicate", [program, program])]:
        row(f"a {why} journal call is not evidence", journal_requests(asked, logged | {"programs": fault}) is None)
    for fault in ({"running": True}, {"unexpected": True}, {"end": ""}, {"end": "exit 0"}, {"argv": [*argv, "extra"]}, {"program": "other"}):
        row(f"a journal with {fault} is not evidence", journal_requests(asked, logged | {"programs": [program | fault]}) is None)
    for result in ([], [{"got": [2]}], [{"got": ["second"]}], [{"raises": "FileNotFoundError"}]):
        row(f"a wrong journal result {result} is not evidence", journal_requests(asked, logged | {"results": result}) is None)
    missing = {"requests": [], "results": [{"raises": "FileNotFoundError"}], "programs": []}
    row("intentional absence supplies no evidence", journal_requests(asked | {"programs": []}, missing) == 0)
    row("unintended absence is invalid", journal_requests(asked, missing) is None)
    row("an unavailable program cannot succeed", journal_requests(asked | {"programs": []}, logged | {"programs": []}) is None)


def inside(room, tree, real_home):
    os.environ["HOME"] = str(room / "home-world")  # the empty room world.py made
    sealed(tree, real_home)
    clock(room)
    outside = Outside(room / "ca", [80, 443, 587, 8100], OUTSIDE)
    trusting = ssl.create_default_context(cafile=str(room / "ca" / "ca.pem"))
    web(outside, trusting)
    mail(outside, trusting)
    drain = [{"call": "calls"}]
    sent = {"got": [["ask", "move", [{"id": "synthetic"}]]]}
    row("mail has an observed request", mail_requests(drain, [sent]) == 1)
    row("mail without a request cannot pass", mail_requests(drain, [{"got": []}]) == 0)
    row("an ordinary return is not a connector call", mail_requests([{"call": "mails.seen"}], [sent]) == 0)
    row("a partial connector transcript is not evidence", mail_requests(drain, [{"got": [["ask", "move", []]]}]) == 0)
    row("a missing answer is not evidence", mail_requests(drain * 2, [sent]) == 0)
    journal_evidence()
    names_and_order(outside)
    space_snapshots(room)
    database()
    programs(room)
    print(f"selftest: {len(said)} rows, {said.count(False)} do not hold")
    print("verdict:", "GREEN" if all(said) else "RED")
    return not all(said)


def run(room, tree, real_home):
    """In a world like a side's; the exit code."""
    authority(room / "ca")
    home = room / "home-world"
    return subprocess.run(
        [
            "/usr/bin/unshare",
            "-nmpf",
            "--mount-proc",
            "--kill-child",
            "--",
            PYTHON,
            "-B",
            str(HERE / "world.py"),
            str(home),
            str(room),
            str(tree),
            "--",
            PYTHON,
            "-B",
            str(HERE / "selftest.py"),
            str(room),
            str(tree),
            str(real_home),
        ],
        stdin=subprocess.DEVNULL,
        timeout=200,
    ).returncode


if __name__ == "__main__":
    room, tree, real_home = (Path(word) for word in sys.argv[1:])
    sys.exit(inside(room, tree, real_home))
