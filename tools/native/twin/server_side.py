"""One server of a twin, in a sealed world of its own (``run.py`` seals it): the made-up outside, programs, HOME and clock; the
server started as it is; the scene played; everything it sent, asked, started and left written down.

    python3 -B server_side.py HOME ROOM OWN BACKEND RUST SCENE         HOME is the world's empty home; the record goes to OWN

RUST names the servers that are the Rust programs in ``ROOM`` (``gateway``, ``stage``, ``gateway,stage`` or ``-``); the others are
the Python of ``BACKEND``.
"""

import asyncio
import base64
import contextlib
import datetime
import hashlib
import io
import json
import os
import re
import shutil
import signal
import sqlite3
import struct
import subprocess
import sys
import time
import wave
from pathlib import Path

HERE = Path(__file__).resolve().parent
TREE = HERE.parents[2]
sys.path[:0] = [str((HERE.parent / "world").resolve()), str(TREE / "backend")]

import websockets  # noqa: E402
from compare import recorded_files  # noqa: E402
from haru_realtime import FRAME_SAMPLES  # noqa: E402
from peers import Peer, Tap, fill, matches  # noqa: E402
from queue_peer import QueuePeer  # noqa: E402
from services import Twin, asked, tone  # noqa: E402
from side import left_behind  # noqa: E402  (the world's)
from world import OUTSIDE  # noqa: E402  # pyright: ignore[reportAttributeAccessIssue] - world.py, not the folder of that name

STAGE_PYTHON = os.environ.get("VELODY_JUDGE_PYTHON", "/usr/bin/python3")  # the stage needs Pillow
GATEWAY, STAGE, TAP = 8121, 8122, 8124
TOKEN = "twin-token"
WHEN = "2026-12-22T14:00:00+09:00"  # every run begins at the same hour of the same day, so that what is said of the time is the same
LISTENS = {"gateway": "velody gateway on ", "stage": "stage on :"}
# Programs that are made up; a start that no table of the scene takes fails the scene. What the gateway starts whatever the
# scene is, is answered by ALWAYS: it reads the tabs, looks for the jobs that are running and tries his calendar.
MADE_UP = ("rex", "gh", "git", "claude", "omp", "ssh", "systemctl", "systemd-run", "journalctl", "ffmpeg", "ffprobe", "yt-dlp")
ALWAYS = [{"program": "rex", "stdout": '{"sessions": []}\n'}, {"program": "systemctl", "argv_has": ["list-units"]}, {"program": "claude", "exit": 1}]
UTTERANCE = 6  # frames: 0.8 s of speech
WITHIN = 30.0  # seconds a step waits for what it names, under load
QUIET, SETTLE = 1.5, 10.0  # the end: nothing new for so long, and so long at most
NOT_YET = re.compile(r"^not yet ported: (\S+) (\S+)", re.M)
LOG_LINE = re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d,\d{3} (\S+) (WARNING|ERROR|CRITICAL) (.*)$", re.M)


class Ended(Exception):
    """A server under test has ended by itself."""


def words_of(scene: dict) -> list[str]:
    """Every utterance of a scene, in order of first use: the phone says the n-th with the n-th tone."""
    found: list[str] = []
    for step in scene["steps"]:
        for item in step.get("say", []):
            if not isinstance(item, int):
                words = item if isinstance(item, str) else item["words"]
                if words not in found:
                    found.append(words)
    return found


class World:
    def __init__(self, home: Path, room: Path, own: Path, backend: Path, rust: str, scene: dict):
        self.home, self.room, self.own, self.backend, self.rust, self.scene = home, room, own, backend, rust.split(","), scene
        self.words = words_of(scene)
        self.servers: dict[str, subprocess.Popen] = {}
        self.links: dict[str, Peer] = {}
        self.bin = own / "bin"
        self.clock = own / "clock"
        self.moved = [int(datetime.datetime.fromisoformat(scene.get("at", WHEN)).timestamp() * 1e9) - time.time_ns(), 0]
        self.began = (time.time_ns() + self.moved[0]) / 1e9
        self.outside = Twin(room / "ca", OUTSIDE, self.words, scene.get("outside", []))
        self.tap = Tap(TAP, STAGE if scene.get("stage") else None)
        self.known: dict = {}  # what a ``wait`` has saved for a later ``send``
        self.ends: list[str] = []  # how the servers that a step has stopped ended
        self.queue = QueuePeer(TOKEN, self.began, scene["queue"]) if "queue" in scene else None

    def fixture(self, name: str) -> Path:
        at = (self.home / name).resolve()
        if not at.is_relative_to(self.home):
            raise ValueError(f"not in fixture HOME: {name}")
        return at

    def put(self, files: dict) -> None:
        for name, content in files.items():
            at = self.fixture(name)
            at.parent.mkdir(parents=True, exist_ok=True)
            part = at.with_name(at.name + ".twin-part")
            part.write_text(content if isinstance(content, str) else json.dumps(content, ensure_ascii=False))
            part.replace(at)

    # ---- before

    def furnish(self) -> None:
        shutil.copytree(TREE / "backend/contracts/play/home", self.home / ".local/share/velody")
        (self.home / ".config/velody").mkdir(parents=True)
        (self.home / ".config/velody/gateway.token").write_text(TOKEN + "\n")
        fonts = self.home / ".local/share/velody/stage/fonts"  # which the machine has downloaded, and the stage reads for every screen
        fonts.mkdir(parents=True)
        (fonts / "catalog.json").write_text(json.dumps([{"family": "Made Up", "category": "sans", "weights": [400], "mood": "plain"}]))
        self.put(fill(self.scene.get("home", {}), {"home": str(self.home)}))
        (self.bin / "log").mkdir(parents=True)
        (self.bin / "table.json").write_text(json.dumps(self.scene.get("programs", []) + ALWAYS))
        for name in MADE_UP:
            (self.bin / name).symlink_to((HERE.parent / "world").resolve() / "fakes.py")
        if any(rule["program"] == "yt-dlp" for rule in self.scene.get("programs", [])):
            # Exercise the CLI fallback regardless of whether the judge venv has the optional external library.
            (self.bin / "yt_dlp.py").write_text('raise ImportError("only the fixture CLI is installed")\n')
        self.clock.write_bytes(struct.pack("qq", *self.moved))

    def environment(self) -> dict:
        data = self.home / ".local/share/velody"
        return {
            "PATH": f"{self.bin}:{self.room / 'tools'}",
            "HOME": str(self.home),
            "LANG": "C.UTF-8",
            "TZ": "Asia/Seoul",
            "TMPDIR": str(self.own),
            "XDG_RUNTIME_DIR": str(self.own),
            "LD_PRELOAD": str(self.room / "clock.so"),
            "VELODY_WORLD_CLOCK": str(self.clock),
            "SSL_CERT_FILE": str(self.room / "ca/ca.pem"),
            "SSL_CERT_DIR": str(self.own / "no-certificates"),
            "PYTHONDONTWRITEBYTECODE": "1",
            **({"PYTHONPATH": str(self.bin)} if (self.bin / "yt_dlp.py").exists() else {}),
            "PYTHONHASHSEED": "0",
            "OPENBLAS_NUM_THREADS": "1",
            "VELODY_STAGE_WS": f"ws://127.0.0.1:{TAP}/control",
            "CUE_DATA": str(data / "stage"),
            "CUE_PORT": str(STAGE),
            "VELODY_HOST": "127.0.0.1",
            "VELODY_PORT": str(STAGE),
        }

    def spawn(self, name: str, command: list[str]) -> tuple[Path, int]:
        """Starts it; its log, and how much of that an earlier start of it wrote."""
        log = self.own / f"{name}.log"
        with log.open("ab") as out:
            before = out.tell()
            self.servers[name] = subprocess.Popen(command, cwd=self.backend, env=self.environment(), stdin=subprocess.DEVNULL, stdout=out, stderr=out)
        return log, before

    async def start(self, name: str, command: list[str]) -> None:
        log, before = self.spawn(name, command)
        async with asyncio.timeout(90):
            while LISTENS[name].encode() not in log.read_bytes()[before:]:
                self.alive()
                await asyncio.sleep(0.02)

    async def open(self) -> None:
        if self.queue is not None:
            await self.queue.start()
        await self.tap.start()
        if self.scene.get("stage"):
            await self.start("stage", self.command("stage"))
        await self.start("gateway", self.command("gateway"))

    def command(self, name: str) -> list[str]:
        if name in self.rust:
            return [str(self.room / f"velody-{name}")]
        if name == "stage":
            return [STAGE_PYTHON, "-B", str(self.backend / "stage/director.py")]
        # The gateway passes its own executable to the connector hook. Run it as its service does.
        return ["/usr/bin/python3", "-B", str(self.backend / "voice_gateway.py")]

    def alive(self) -> None:
        for name, process in self.servers.items():
            if process.poll() is not None:
                raise Ended(name)

    # ---- the steps

    def link(self, name: str) -> Peer:
        return self.links[name]

    async def step(self, step: dict) -> None:
        on = step.get("on", "phone")
        if "send" in step:
            step = step | {"send": fill(step["send"], self.known)}
        if "open" in step:
            await self.connect(step)
        elif "send" in step:
            if on == "stage":
                await self.tap.send(step["send"])
            elif self.link(on).line == "cast":
                for n in range(step.get("times", 1)):
                    frame = step["send"] | ({"at": step["send"]["at"] + n} if "kind" in step["send"] else {})
                    await self.link(on).send([frame])
                    if "seen" in step:
                        await self.wait({step["seen"]: {"kind": frame["kind"], "at": frame["at"]}}, {})
            else:
                await self.link(on).ws.send(json.dumps(step["send"], ensure_ascii=False))
        elif "stall" in step:
            self.link(step["stall"]).stall()
        elif "resume" in step:
            self.link(step["resume"]).flowing.set()
        elif "mark" in step:
            self.known[step["mark"]] = self.outside.count(step["outside"])
        elif "home" in step:
            self.put(step["home"])
        elif "news" in step:
            if self.queue is None:
                raise ValueError("news needs a fixture queue")
            await self.queue.news(step["news"])
        elif "raw" in step:
            await self.link(on).ws.send(step["raw"])
        elif "hex" in step:
            await self.link(on).ws.send(bytes.fromhex(step["hex"]))
        elif "mic" in step:
            self.link(on).listen(step["mic"])
        elif "say" in step:
            await self.say(self.link(on), step["say"])
        elif "stop" in step:
            self.ends.append(f"{step['stop']} {await asyncio.to_thread(self.stop, step['stop'])}")
            del self.servers[step["stop"]]
        elif "start" in step:
            await self.start(step["start"], self.command(step["start"]))
            if step["start"] == "gateway":
                await self.ready()
        elif "release" in step:
            self.outside.release(step["release"])
        elif "clock" in step:
            self.jump(step["clock"])
        elif "cut" in step:
            link = self.link(step["cut"])
            link.listen(False)
            link.ws.transport.abort()
        elif "close" in step:
            link = self.link(step["close"])
            link.listen(False)
            if link.ws is not None:  # an opening that was refused left no line
                await link.ws.close()
        elif "wait" in step:
            await self.wait(fill(step["wait"], self.known), step.get("save", {}))
        else:
            raise ValueError(f"a step the twin does not know: {step}")

    async def connect(self, step: dict) -> None:
        name = step["open"]
        link = self.links.get(name)
        if link is None:
            line = step.get("line", "stage-page" if name.startswith("page") else "phone")
            spec = {"line": line, "origin": step.get("origin"), "token": step.get("token", TOKEN), "query": step.get("query", {})}
            if line == "cast":
                spec["end"] = "receiver" if "watch" in spec["query"] else "sender"
            link = self.links[name] = Peer(name, spec, f"127.0.0.1:{GATEWAY if line == 'phone' else STAGE}", TOKEN)
        try:
            await link.open({})
        except websockets.InvalidStatus as refused:
            link.log.append(("refused", refused.response.status_code))

    async def say(self, link: Peer, items: list) -> None:
        link.listen(True)
        for item in items:
            if isinstance(item, int):
                link.queued.extend([bytes(FRAME_SAMPLES * 2)] * item)
            else:
                words, frames = (item, UTTERANCE) if isinstance(item, str) else (item["words"], item.get("frames", UTTERANCE))
                link.queued.extend(tone(self.words.index(words), frames))
        while link.queued:
            self.alive()
            await asyncio.sleep(0.02)

    def jump(self, seconds: float) -> None:
        if self.queue is not None:
            self.queue.offset += seconds
        self.moved = [moved + int(seconds * 1e9) for moved in self.moved]
        with self.clock.open("r+b") as face:
            face.write(struct.pack("qq", *self.moved))
        for process in self.servers.values():
            process.send_signal(signal.SIGRTMIN + 5)

    def met(self, wanted: dict, save: dict) -> bool:
        if "turn" in wanted:
            path = self.fixture(".local/share/velody/memory.db")
            if not path.is_file():
                return False
            with contextlib.closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0.1)) as db:
                row = db.execute("SELECT role, text FROM turns ORDER BY id DESC LIMIT 1").fetchone()
            return row is not None and matches(wanted["turn"], {"role": row[0], "text": row[1]})
        if "file" in wanted:
            try:
                content = self.fixture(wanted["file"]).read_text()
                return matches(wanted["json"], json.loads(content)) if "json" in wanted else matches(wanted["text"], content)
            except FileNotFoundError, json.JSONDecodeError:
                return False
        if "outside" in wanted:
            return self.outside.count(wanted["outside"]) >= wanted.get("nth", 1)
        if "program" in wanted:
            return any(
                p["program"] == wanted["program"] and all(arg in p["argv"] for arg in wanted.get("argv_has", ())) and ("end" not in wanted or p.get("end") == wanted["end"]) for p in self.programs()
            )
        if "closed" in wanted:
            return any(kind in ("closed", "refused") for kind, _ in self.link(wanted["closed"]).log)
        if "sound" in wanted:
            link = self.link(wanted.get("on", "phone"))
            return sum(kind == "sound" for kind, _ in link.log[link.cursor :]) >= wanted["sound"]
        ((who, want),) = wanted.items()
        book = self.tap if who == "stage" else self.queue if who == "queue" else self.link(who)
        if book is None:
            raise ValueError("waiting for a queue request needs a fixture queue")
        for at in range(book.cursor, len(book.log)):
            kind, value = book.log[at]
            if kind in ("message", "invalid", "to_stage", "from_stage") and matches(want, value):
                book.cursor = at + 1
                for name, field in save.items():
                    saved = value
                    for part in field.split("."):
                        saved = saved[int(part)] if isinstance(saved, list) else saved[part]
                    self.known[name] = saved
                return True
        return False

    async def wait(self, wanted: dict, save: dict) -> None:
        while not self.met(wanted, save):
            self.alive()
            await asyncio.sleep(0.01)

    async def settle(self) -> None:
        """Until nothing new is sent, asked or started for ``QUIET``: before the first step, when the server is at its beginning
        work, and after the last, when anything it still says belongs to the record."""

        def news():
            started = sum(1 for _ in (self.bin / "log").glob("*.json"))
            return (sum(len(link.log) for link in self.links.values()), len(self.tap.log), len(self.outside.records), started)

        loop = asyncio.get_running_loop()
        end, since, seen = loop.time() + SETTLE, loop.time(), news()
        while loop.time() < end and loop.time() - since < QUIET:
            await asyncio.sleep(0.05)
            self.alive()
            if (now := news()) != seen:
                seen, since = now, loop.time()

    async def ready(self) -> None:
        """The gateway has its line to the stage and is done with what it does when it starts, so that no scene races with that.
        What is told to phones when the stage comes back would otherwise depend on which was first."""
        with contextlib.suppress(TimeoutError):  # a server without that line yet plays as far as it gets
            async with asyncio.timeout(SETTLE):
                while self.tap.gateway is None:
                    self.alive()
                    await asyncio.sleep(0.01)
        await self.settle()

    async def play(self) -> dict:
        steps, took, stopped = [], [], None
        loop = asyncio.get_running_loop()
        try:
            await self.open()
            await self.ready()
            for number, step in enumerate(self.scene["steps"], 1):
                began = loop.time()
                try:
                    async with asyncio.timeout(step.get("within", WITHIN)):
                        await self.step(step)
                except TimeoutError:
                    stopped = f"step {number} was not reached: {json.dumps(step, ensure_ascii=False)}"
                except websockets.ConnectionClosed:
                    stopped = f"step {number} found its line closed: {json.dumps(step, ensure_ascii=False)}"
                steps.append(f"{number} {'failed' if stopped else 'ok'}")
                took.append(round(loop.time() - began, 2))
                if stopped:
                    break
            await self.settle()
        except Ended as ended:
            stopped = f"the {ended} ended by itself"
        except TimeoutError:
            stopped = "a server did not come to listen"
        record = await self.collect()
        if not stopped:
            for check in self.scene.get("expect", []):
                line = record["outside"].get(check["outside"], []) if "outside" in check else record[check["on"]]
                want = fill(check["match"], self.known)
                start = self.known[check["after"]] if "after" in check else 0
                count = sum(matches(want, entry) for entry in line[start:])
                if count != check["count"]:
                    stopped = f"expected {check}, saw {count}"
                    break
        return {"steps": steps, "took": took, "stopped": stopped} | record

    # ---- after

    async def collect(self) -> dict:
        for link in self.links.values():
            link.listen(False)
            link.flowing.set()
            if link.ws is not None:
                await link.ws.close()
            if link.reader is not None:
                await link.reader
        if self.links and all(process.poll() is None for process in self.servers.values()):
            await self.settle()
        ends = self.ends + [f"{name} {self.stop(name)}" for name in reversed(list(self.servers))]
        if self.queue is not None:
            await self.queue.stop()
            (self.own / "queue-wire.json").write_text(json.dumps(self.queue.log, ensure_ascii=False))
        left = await asyncio.to_thread(still_running)
        records = self.outside.settle()
        await self.tap.stop()
        said = "".join(at.read_text(errors="replace") for at in sorted(self.own.glob("*.log")) if at.stem in LISTENS)
        not_yet = NOT_YET.search(said)
        return {
            **{name: rendered(link.log, self.outside.clips) for name, link in self.links.items()},
            **({"queue": self.queue.transcript()} if self.queue is not None else {}),
            "stage": [list(entry) for entry in self.tap.log],
            "outside": by_service(records),
            "programs": self.programs(),
            "files": recorded_files(self.home, left_behind(self.home)),
            "log": log_of(said),
            "end": {"servers": ends, "left": left},
            "not_yet": f"{not_yet[1]} {not_yet[2]}" if not_yet else None,
            "tail": said[-3000:],
            "began": self.began,
            "folders": {"own": str(self.own), "backend": str(self.backend)},
        }

    def stop(self, name: str) -> str:
        process = self.servers[name]
        if process.poll() is None:
            process.send_signal(signal.SIGTERM)
        try:
            code = process.wait(10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            return "does not stop in 10 s"
        return signal.Signals(-code).name if code < 0 else f"exit {code}"

    def programs(self) -> list[dict]:
        return [json.loads(at.read_text()) for at in sorted((self.bin / "log").glob("*.json"))]


def still_running() -> list[str]:
    """What the servers have left running, after a moment to end by itself; every process of this space is theirs or this one."""
    for _ in range(40):
        left = []
        for at in Path("/proc").glob("[0-9]*"):
            if int(at.name) == os.getpid():
                continue
            try:
                state = (at / "stat").read_text().rsplit(")", 1)[1].split()[0]
                words = (at / "cmdline").read_bytes().split(b"\0")
            except OSError:
                continue
            if state != "Z":
                left.append(" ".join(Path(word.decode("utf-8", "replace")).name for word in words if word))
        if not left:
            break
        time.sleep(0.05)
    return sorted(left)


def rendered(log: list[tuple], clips: dict) -> list:
    """What came on a line, in order; a made-up recording once, where it began, with how much of it came."""
    out, playing, sounds = [], {}, []
    for kind, value in log:
        if kind == "sound":
            if (clip := clips.get(value)) is None:
                out.append({"sound of no recording": len(value), "sha": hashlib.sha256(value).hexdigest()[:16]})
                continue
            text, i, of = clip
            entry = playing.get(text)
            if entry is None or i != entry["first"] + entry["frames"]:
                entry = playing[text] = {"sound": text, "first": i, "frames": 0, "of": of}
                out.append(entry)
                sounds.append(entry)
            entry["frames"] += 1
        else:
            out.append(value if kind == "message" else {kind: value})
    for entry in sounds:
        if entry["first"] == 0 and entry["frames"] == entry["of"]:
            del entry["first"], entry["frames"]
        else:
            entry["cut"] = True
    return out


def by_service(records: list[dict]) -> dict:
    out: dict[str, list] = {}
    for record in records:
        service = asked(record["host"], record["method"], record["path"], record["body"])[0]
        body = record["body"]
        if isinstance(body, str):
            try:
                body = json.loads(body)
            except ValueError:
                pass
        if service == "stt" and isinstance(body, dict) and "audio_wav_b64" in body:
            with wave.open(io.BytesIO(base64.b64decode(body["audio_wav_b64"])), "rb") as w:
                sound = w.readframes(w.getnframes())
            body = body | {"audio_wav_b64": {"frames": len(sound) // (FRAME_SAMPLES * 2), "sha": hashlib.sha256(sound).hexdigest()[:16]}}
        one = {"method": record["method"], "path": record["path"], "headers": [h for h in record["headers"] if h[0] in ("authorization", "content-type")], "body": body}
        for key in ("unexpected", "gave_up", "to", "frames"):
            if key in record:
                one[key] = record[key] if key != "gave_up" else True
        out.setdefault(service, []).append(one)
    return out


def log_of(said: str) -> list[list[str]]:
    """The warnings and errors: who, how bad, and what kind (the words up to the first thing that was filled in)."""
    kinds = {(who, level, re.sub(r"\d+", "N", re.split(r"[:'\"(\[]", words, maxsplit=1)[0]).strip()) for who, level, words in LOG_LINE.findall(said)}
    return sorted(map(list, kinds))


def main() -> None:
    home, room, own, backend = (Path(word) for word in sys.argv[1:5])
    rust, scene = sys.argv[5], json.loads(Path(sys.argv[6]).read_text())
    world = World(home, room, own, backend, rust, scene)
    world.furnish()
    record = asyncio.run(world.play())
    (own / "record.json").write_text(json.dumps(record, ensure_ascii=False, indent=1, default=repr))


if __name__ == "__main__":
    main()
