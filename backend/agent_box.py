#!/usr/bin/env python3
"""One job of the agent in a box of its own, and the broker that is its only way out.

    agent_box.py <folder of the job>        started by ``agent_jobs.start`` as a service of the user's systemd

The box (bubblewrap) starts from nothing: programs of the system, read-only; an empty home; a folder for its work. No file of the boss, no key, no
socket, no process and no network of this machine is in it. Whatever runs there can spoil its own work and nothing else.

What it needs from outside goes through one socket to the broker here, which knows a short list of requests: the language model, and what
``agent_reach`` may look at. What it wants to have done outside it can only propose (``agent_acts.freeze``); the gateway asks the boss and does it.

A job that reads his mail or calendar has another list: those, the model, and proposals about them (which he presses for), and nothing else. Its work, its conversation and its proposals are never on a disk.

Two boxes that run at the same time are not wholly shut off from each other. So a job that reads his mail or calendar runs alone (``agent_jobs``)."""

from __future__ import annotations

import contextlib
import errno
import http.client
import json
import os
import shutil
import socketserver
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import agent_acts
import agent_reach
import model_choice
import private_read
import remote_phone

HERE = Path(__file__).resolve().parent
PROXY = ("127.0.0.1", int(os.environ.get("VELODY_MODEL_PORT", "10100")))
LIBS = Path.home() / ".local/share/velody/agent-libs"  # python packages for documents (deploy/install-services.sh)
NATIVES = Path.home() / ".omp/natives"
ETC = ("ld.so.cache", "localtime", "fonts", "alternatives", "mime.types", "magic", "ImageMagick-7", "python3", "papersize")
KEEPS_S = 3600  # so long the answer of a private job waits, in memory, for a gateway that is away
ANSWER_BYTES = 4 << 20  # the box can stretch the file that its answer is written into, and the gateway reads all of it

READS = {"search_web", "open_page", "find_files", "bring", "computer", "git_log", "rex_tabs", "rex_tab", "rex_screen", "mac_look", "mac_bring"}
LISTS = {"find_files", "computer", "rex_tabs", "mac_look"}  # names and sizes; one more look at the same list needs no new yes
# What of a request goes on to the model; nothing in it makes the proxy or the provider fetch anything. The rest is left out.
PLAIN = {"stream", "temperature", "top_p", "max_tokens", "max_completion_tokens", "reasoning_effort", "parallel_tool_calls", "tool_choice"}
OF_A_MESSAGE = {"role", "name", "tool_call_id", "reasoning_content", "reasoning"}


def reach(spec: dict) -> set[str]:
    """What this job may ask its broker for."""
    if spec["private"]:
        read = {name for name, consents in private_read.TOOLS.items() if any(consent in spec["means"] for consent in consents)}
        return read | {"propose"} if read else read  # what it proposes is only about his mail and calendar (``agent_acts.PRIVATE_ACTS``), and he presses for it
    return {"search_web", "open_page"} if spec["chore"] else {*READS, "phone", "progress", "propose"}


def model_request(body: bytes, models: list[str]) -> bytes:
    """A request for the language model with nothing else in it; ``ValueError`` when it is something else."""
    asked = json.loads(body)
    if asked.get("model") not in models:
        raise ValueError("not a model of this job")
    kept = {"model": asked["model"], **_plain(asked, PLAIN), "messages": [_message(message) for message in asked["messages"]]}
    if isinstance(asked.get("stream_options"), dict):
        kept["stream_options"] = {"include_usage": asked["stream_options"].get("include_usage") is True}
    if asked.get("tools"):
        kept["tools"] = [_tool(tool) for tool in asked["tools"]]
    return json.dumps(kept, ensure_ascii=False).encode()


def _plain(given: dict, keys: set[str]) -> dict:
    return {key: given[key] for key in given.keys() & keys if given[key] is None or isinstance(given[key], (str, int, float))}


def _message(message: dict) -> dict:
    kept, content = _plain(message, OF_A_MESSAGE), message.get("content")
    if isinstance(content, list):
        content = [_part(part) for part in content]
    elif not isinstance(content, (str, type(None))):
        raise ValueError("content is text or a list")
    if message.get("tool_calls"):
        kept["tool_calls"] = [{**_plain(call, {"id", "index"}), "type": "function", "function": _plain(call["function"], {"name", "arguments"})} for call in message["tool_calls"]]
    return {**kept, "content": content}


def _part(part: dict) -> dict:
    if part.get("type") == "text":
        return {"type": "text", "text": str(part["text"])}
    if part.get("type") == "image_url" and str(part["image_url"]["url"]).startswith("data:"):
        return {"type": "image_url", "image_url": _plain(part["image_url"], {"url", "detail"})}
    raise ValueError("only text and pictures that are in the request")


def _tool(tool: dict) -> dict:
    if tool.get("type") != "function":
        raise ValueError("only tools of the agent itself")
    about = tool["function"]
    return {"type": "function", "function": {**_plain(about, {"name", "description", "strict"}), "parameters": about.get("parameters") or {"type": "object", "properties": {}}}}


class Broker(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

    def handle_error(self, request, client_address) -> None:
        print(f"not answered: {type(sys.exception()).__name__}", file=sys.stderr)

    def __init__(self, path: Path, spec: dict, folder: Path, box: dict[str, Path], shared: Path):
        self.spec, self.folder, self.box, self.shared = spec, folder, box, shared
        self.acts_dir = (Path(spec["memory"]) if spec["private"] else folder) / "acts"  # as ``agent_jobs.Job.acts_dir``
        self.reach = reach(spec)
        self.web = agent_reach.Web(spec["order"])
        self.acts = len(list(self.acts_dir.glob("*")))
        self.lock, self.asking = threading.Lock(), threading.Lock()
        self.shown: list[str] = []  # what he knew that it had read when he let it use the web
        self.known: dict[str, object] = {}  # what each of it held when it was last looked at
        self.asked = self.forbidden = False  # ``forbidden``: he has refused the web
        self.unlisted = False  # what it has read could not all be listed: then he cannot be asked about the web
        self.touching = threading.Lock()  # one thing at a time on a phone
        self.phones: dict[str, bool] = {}  # serial -> what he said when asked whether this job may look at it and touch it
        if not spec["private"]:
            for left in shared.parent.glob("mac-*"):  # what a broker that was killed had brought from the Mac and not looked through
                left.unlink(missing_ok=True)
            try:
                self.has_read("")
                self._left_behind()
            except (OSError, ValueError):
                self.unlisted = True
        super().__init__(str(path), Request)

    def read(self) -> list[str]:
        """What of his this job has read; it goes along to a job that goes on with this one."""
        with contextlib.suppress(FileNotFoundError):
            return (Path(self.spec["work"]) / "read").read_text().splitlines()
        return []

    def _left_behind(self) -> None:
        """What a box before this one brought from the Mac or a phone, and could not list."""
        came: dict[str, list[str]] = {"mac": [], "phone": []}
        for folder, names in came.items():
            with contextlib.suppress(FileNotFoundError):
                names += sorted(os.listdir(self.shared / folder))
        listed = self.read()
        for name in came["mac"]:
            if not any(one.startswith("맥의 ") and (one.endswith(f"/{name}") or one == f"맥의 {name}") for one in listed):
                self.has_read(agent_reach.line(f"맥의 파일: {name}", 200))
        if came["phone"] and not any(one.startswith("폰 ") for one in listed):
            self.has_read("폰 화면: 앞서 한 일")

    def has_read(self, seen: str, holds: object = None) -> None:
        """Adds to that ``seen`` and every file of his that lies in the box now, whatever the call that brought it has said. ``holds``: what was in it.
        When that is not what was in it before, his yes for it is over."""
        try:
            self._list(seen, holds)
        except BaseException:
            self.unlisted = True
            raise

    def _list(self, seen: str, holds: object) -> None:
        files, now = self.shared / "files", {seen: holds} if seen else {}

        def broken(exc: OSError) -> None:
            if not isinstance(exc, FileNotFoundError):
                raise exc

        for top, _, names in os.walk(files, onerror=broken):
            for path in (Path(top, name) for name in sorted(names)):
                about = path.stat()
                now[agent_reach.line(f"~/{path.relative_to(files)}", 4096)] = (about.st_size, about.st_mtime_ns)
        self.shown = [one for one in self.shown if one not in now or now[one] is None or now[one] == self.known.get(one)]
        self.known |= now
        before = set(self.read())
        if new := [one for one in now if one not in before]:
            with open(Path(self.spec["work"]) / "read", "a") as listed:
                listed.writelines(f"{one}\n" for one in new)

    def propose(self, kind: str, given, read: list[str] | None = None) -> int:
        with self.lock:
            self.acts += 1
            number = self.acts
        if number > 60:
            raise agent_reach.Refused("한 일에서 바깥일은 예순 번까지다")
        if self.spec["private"]:  # any of what it has read may stand in what goes out
            read = ["보스의 메일이나 일정"]
        # Not while a file is on its way in, and nothing comes in while it is frozen: what it names as read is all that can stand in it.
        with self.asking if read is None else contextlib.nullcontext():
            agent_acts.freeze(kind, given, self.box, self.acts_dir / str(number), self.read() if read is None else read)
        return number

    def answered(self, number: int) -> dict:
        """What came of a proposal that this broker waits for itself."""
        done = self.acts_dir / str(number) / "done.json"
        while not done.exists():
            time.sleep(0.3)
        return json.loads(done.read_text())

    def may_search(self, name: str, given: dict) -> None:
        """What a job has read of his could leave in what it searches for, and in which pages it opens. So he is asked, with the first
        of it before his eyes, and then it is little. His yes is for what was named to him: when the job has read more since, he is asked again."""
        with self.asking:  # not while a file is on its way in: it stands in the box before it stands in the list
            if self.unlisted:
                raise agent_reach.Refused("이 일이 보스의 무엇을 읽었는지 다 적지 못해서, 인터넷을 써도 되는지 물을 수 없다. 찾지 않고 끝낸다")
            read = self.read()
            if not self.forbidden and (new := [one for one in read if one not in self.shown]):
                self.web.little()
                self.web.check(name, given)
                about = {"what": name, "text": given.get("query" if name == "search_web" else "url"), "searches": self.web.searches, "pages": self.web.pages, "more": self.asked}
                agreed = self.answered(self.propose("web", about, new + [one for one in read if one in self.shown]))["ok"]
                self.asked, self.forbidden, self.shown = True, not agreed, read
        if self.forbidden:
            raise agent_reach.Refused("보스의 파일을 읽은 일이라 인터넷을 써도 되는지 물었는데 보스가 허락하지 않았다. 찾지 않고 끝낸다")

    def phone(self, given: dict) -> str:
        """A phone over adb (``remote_phone``). He lets this job at it once, unless he has let every job at it; a step that is hard to take back, or of which the screen does not say
        what it does, is put to him again, and the gateway does it after his press."""
        with self.touching:
            if not given.get("device"):
                return remote_phone.devices()
            serial, step = remote_phone.named(given["device"]), remote_phone.step(given)
            remote_phone.reach(serial)  # which phone it is, is told only once it is connected
            if serial not in self.phones:
                self.phones[serial] = remote_phone.standing(serial) or self.answered(self.propose("phone_use", {"device": serial}))["ok"]
            if not self.phones[serial]:
                raise agent_reach.Refused("보스가 이 폰을 원격으로 조작해도 된다고 하지 않았다. 하지 않았다")
            if step["do"] == "apps":
                text = remote_phone.apps(serial)
                with self.asking:
                    self.has_read(f"폰의 앱 목록: {serial}")
                return text
            if step["do"] != "look":
                if remote_phone.judge(serial, step)["ask"]:
                    done = self.answered(self.propose("phone_step", {"device": serial, "step": step}))
                    if not done["ok"]:
                        raise agent_reach.Refused(done["text"])
                else:
                    remote_phone.perform(serial, step)
                remote_phone.settle()
            with self.asking:
                text = remote_phone.view(serial, self.shared / "phone", given.get("picture") is True)
                self.has_read(f"폰 화면: {serial}", text)
            return text

    def look(self, name: str, given: dict) -> str:
        if name not in self.reach and not (name == "outcome" and "propose" in self.reach):
            raise agent_reach.Refused("이 일에서는 쓸 수 없다")
        if name in private_read.TOOLS:
            return private_read.read(name, given, self.spec["means"])[:125_000]
        if name == "progress":
            sentence = " ".join(str(given.get("sentence") or "").split())[:200]
            (self.folder / "doing.part").write_text(sentence)
            (self.folder / "doing.part").replace(self.folder / "doing")
            return "ok"
        if name == "propose":
            kind = str(given.get("kind"))
            if kind in ("web", "phone_use", "phone_step"):  # the broker asks these itself
                raise agent_reach.Refused(f"그런 일은 없다: {kind}")
            if self.spec["private"] and kind not in agent_acts.PRIVATE_ACTS and kind != "choose":
                raise agent_reach.Refused("메일이나 일정을 읽는 일에서는 메일과 일정 말고는 바꿀 수 없다")
            if not self.spec["private"] and kind in agent_acts.SEEN_ACTS:
                raise agent_reach.Refused("그 일은 메일이나 일정을 읽은 일에서만 할 수 있다")
            return str(self.propose(kind, given.get("given")))
        if name == "outcome":
            act = self.acts_dir / str(int(given.get("act") or 0))
            if not act.is_dir():
                raise agent_reach.Refused("그런 제안이 없다")
            if not (act / "done.json").exists():
                return ""
            done, about = (act / "done.json").read_text(), json.loads((act / "act.json").read_text())
            if about["kind"] == "command" and json.loads(done)["ok"]:  # what it has printed may be anything of his
                with self.asking:
                    self.has_read(agent_reach.seen("command", about, done), done)
            return done
        if name == "phone":
            return self.phone(given)
        if name in ("search_web", "open_page"):
            self.may_search(name, given)
        if name == "search_web":
            return self.web.search(given)
        if name == "open_page":
            return self.web.open(given, self.shared)
        call = getattr(agent_reach, name)
        with self.asking:
            seen, holds = "", None
            try:
                text = call(given, self.shared) if name in ("bring", "mac_bring") else call(given)
                seen = agent_reach.seen(name, given, text)
                if name == "bring" and "가져오지 않은 것 " in text:  # their names are told to the job, though no file of them came
                    named = []  # of a folder, or of what a link on the way leads to
                    for asked in map(str, given["paths"][:200]):
                        top = agent_reach.in_home(asked)
                        if top.is_dir() or str(top) != os.path.normpath(os.path.join(agent_reach.HOME, agent_reach.as_his(asked))):
                            named.append(agent_reach.told(top))
                    if named:
                        seen = agent_reach.line(f"파일 이름: {', '.join(named)}", 200)
                holds = text if name not in LISTS else None
            finally:  # what broke off may have left something in the box
                self.has_read(seen, holds)
        return text


class Request(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    server: Broker

    def log_message(self, *_) -> None:
        pass

    def answer(self, code: int, text: str, kind: str = "text/plain; charset=utf-8") -> None:
        body = text.encode("utf-8", "replace")
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self) -> None:
        size = int(self.headers.get("Content-Length") or 0)
        if size < 0:  # read as it stands, it would be read without end
            return self.answer(404, "no such way")
        if self.path == "/v1/chat/completions" and size < 64 << 20:
            return self.think(self.rfile.read(size))
        if not self.path.startswith("/v/") or size > 4 << 20:
            return self.answer(404, "no such way")
        try:
            given = json.loads(self.rfile.read(size) or b"{}")
            self.answer(200, self.server.look(self.path[3:], given if isinstance(given, dict) else {}))
        except agent_reach.Refused as exc:
            self.answer(403, str(exc))
        except (OSError, ValueError, KeyError, TypeError, AttributeError, http.client.HTTPException, subprocess.SubprocessError) as exc:
            asked = self.path if self.path[3:] in self.server.reach | {"outcome"} else "/v/?"  # the box chooses the path: words of his could stand in it
            print(f"{asked}: {type(exc).__name__}: {'' if self.server.spec['private'] else exc}", file=sys.stderr)
            self.answer(500, f"하지 못했다: {type(exc).__name__}")

    def think(self, body: bytes) -> None:
        try:
            body = model_request(body, self.server.spec["models"])
        except (ValueError, KeyError, TypeError, AttributeError) as exc:
            return self.answer(400, str(exc))
        line = http.client.HTTPConnection(*PROXY, timeout=600)
        try:
            line.request("POST", "/v1/chat/completions", body, {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"})
            reply = line.getresponse()
            self.send_response(reply.status)
            self.send_header("Content-Type", reply.getheader("Content-Type") or "application/json")
            self.end_headers()
            while piece := reply.read1(1 << 16):
                self.wfile.write(piece)
                self.wfile.flush()
        except OSError as exc:
            with contextlib.suppress(OSError):
                self.answer(502, type(exc).__name__)
        finally:
            line.close()


def settings(models: list[str]) -> dict[str, str]:
    """All the agent in the box knows of this machine."""
    listed = "\n".join(f"      - {{id: {model}, name: {model}, reasoning: true, input: [text, image], contextWindow: {1048576 if model in model_choice.DMVM_MODELS else 400000}, maxTokens: 32000, thinking: {{mode: effort, efforts: [low, high, max]}}}}" for model in models)
    main = f"velody/{models[0]}"
    return {"models.yml": f"providers:\n  velody:\n    baseUrl: http://127.0.0.1:9000/v1\n    api: openai-completions\n    apiKey: none\n    models:\n{listed}\n",
            "config.yml": "autolearn: {enabled: false}\nmemory: {backend: off}\n" + "modelRoles: {" + ", ".join(f"{role}: {main}" for role in ("default", "smol", "slow", "plan", "task", "tiny", "judge", "vision", "commit", "advisor")) + "}\n",
            "passwd": f"agent:x:{os.getuid()}:{os.getgid()}::/home/agent:/bin/bash\n", "group": f"agent:x:{os.getgid()}:\n"}


def box_of(spec: dict, given: Path, socket: Path, box: dict[str, Path], shared: Path) -> list[str]:
    """The box, from nothing up. ``given``: the files made for it; ``box``: the folders it may write to."""
    args = ["--unshare-all", "--unshare-user", "--disable-userns", "--assert-userns-disabled", "--new-session", "--die-with-parent", "--hostname", "box", "--clearenv"]
    env = {"HOME": "/home/agent", "PATH": "/usr/bin:/bin", "TMPDIR": "/tmp", "LANG": "C.UTF-8", "TZ": "Asia/Seoul", "PYTHONPATH": "/opt/libs", "MPLBACKEND": "Agg", "PI_NO_TITLE": "1",
           "VELODY_REACH": ",".join(sorted(reach(spec))), "VELODY_THINKING": spec["thinking"]}
    for key, value in env.items():
        args += ["--setenv", key, value]
    args += ["--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/sbin", "/sbin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--ro-bind", "/dev/null", "/proc/keys", "--dev", "/dev",
             "--size", str(2 << 30), "--tmpfs", "/tmp", "--size", str(1 << 30), "--tmpfs", "/home/agent", "--ro-bind-try", str(NATIVES), "/home/agent/.omp/natives"]
    for name in ETC:
        args += ["--ro-bind-try", f"/etc/{name}", f"/etc/{name}"]
    args += ["--ro-bind", str(given / "passwd"), "/etc/passwd", "--ro-bind", str(given / "group"), "/etc/group", "--ro-bind", str(socket), "/run/broker.sock",
             "--ro-bind", spec["omp"], "/opt/velody/omp", "--ro-bind-try", str(LIBS), "/opt/libs"]
    for name, place in (("agent_inside.py", HERE), ("agent_tools.mjs", HERE), ("system.md", given), ("models.yml", given), ("config.yml", given)):
        args += ["--ro-bind", str(place / name), f"/opt/velody/{name}"]
    args += ["--ro-bind", str(shared), "/in"]
    for name in ("work", "session"):
        args += ["--bind", str(box[name]), f"/{name}"] if name in box else ["--size", str(1 << 30), "--tmpfs", f"/{name}"]
    return [*args, "--remount-ro", "/", "--chdir", "/work"]


def no_keyring() -> bytes:
    """A filter for the kernel (seccomp): no calls to its keyrings, where boxes of one user could leave each other notes."""
    arch, calls, opens = {"x86_64": (0xC000003E, (248, 249, 250, 425), 41), "aarch64": (0xC00000B7, (217, 218, 219, 425), 198)}[os.uname().machine]
    load, equal, above, give = 0x20, 0x15, 0x35, 0x06
    refuse = 0x00050000 | errno.EPERM
    lines = [(load, 0, 0, 4), (equal, 1, 0, arch), (give, 0, 0, refuse), (load, 0, 0, 0), (above, 0, 1, 0x40000000), (give, 0, 0, refuse)]
    for call in calls:
        lines += [(equal, 0, 1, call), (give, 0, 0, refuse)]
    lines += [(equal, 0, 3, opens), (load, 0, 0, 16), (equal, 0, 1, 40), (give, 0, 0, refuse), (give, 0, 0, 0x7FFF0000)]
    return b"".join(struct.pack("HBBI", *line) for line in lines)


def main(folder: Path) -> int:
    spec = json.loads((folder / "spec.json").read_text())
    memory = Path(spec["memory"])  # a folder that is never on a disk
    given, socket = memory / "given", memory / "broker.sock"
    given.mkdir(mode=0o700)
    shared = memory / "in" if spec["private"] else Path(spec["work"]) / "in"
    box = {} if spec["private"] else {"work": Path(spec["work"]) / "work", "session": Path(spec["work"]) / "session"}
    for place in (shared, *box.values()):
        place.mkdir(parents=True, exist_ok=True, mode=0o700)
    for name, text in settings(spec["models"]).items():
        (given / name).write_text(text)
    shutil.copy(folder / "system.md", given / "system.md")
    broker = Broker(socket, spec, folder, {**box, "in": shared}, shared)
    threading.Thread(target=broker.serve_forever, daemon=True).start()
    reading, writing = os.pipe()
    os.write(writing, b"\0".join(arg.encode() for arg in box_of(spec, given, socket, box, shared)) + b"\0")  # not on the command line, which the box can see
    os.close(writing)
    filtering, writing = os.pipe()
    os.write(writing, no_keyring())
    os.close(writing)
    with open(memory / "prompt.txt", "rb") as prompt, open(memory / "out.part", "wb") as out, open(os.devnull if spec["private"] else folder / "err.txt", "ab") as err:
        # guard: child-timeout: systemd ends the whole unit after LONGEST_S (agent_jobs.py)
        code = subprocess.run(["bwrap", "--args", str(reading), "--seccomp", str(filtering), "/usr/bin/python3", "/opt/velody/agent_inside.py", *spec["models"]], stdin=prompt, stdout=out, stderr=err, pass_fds=(reading, filtering),
                              env={"PATH": os.environ["PATH"]}).returncode  # the box can read the surroundings of bwrap itself
    broker.shutdown()
    out = memory / "out.txt" if spec["private"] else folder / "out.txt"
    if (memory / "out.part").stat().st_size > ANSWER_BYTES:
        os.truncate(memory / "out.part", ANSWER_BYTES)
    shutil.move(memory / "out.part", out)
    (folder / "exit.part").write_text(str(code))
    (folder / "exit.part").replace(folder / "exit")
    until = time.time() + KEEPS_S
    while spec["private"] and out.exists() and time.time() < until:
        time.sleep(2)
    shutil.rmtree(memory, ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(Path(sys.argv[1])))
