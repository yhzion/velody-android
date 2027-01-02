"""Every conversation of backend/contracts/play against the Python gateway, stage and bridge, and against the queue
program built from this tree, each on a free port with a home of its own. Conversations share a server and are played
side by side, but for those marked ``alone``; every conversation of the queue has a server of its own, for the queue
file is its state. Where the queue is not built, its conversations are skipped by name. The Rust gateway, once built,
plays those it can. Run with
``--serve HIS_HOME SCRIPT`` this file starts one server that can call nobody, start no program and open nothing of his."""
import hashlib
import json
import os
import pwd
import runpy
import secrets
import shutil
import signal
import site
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect

BACKEND = Path(__file__).resolve().parents[1]
PLAY = BACKEND / "contracts" / "play"
SCRIPTS = {"gateway": "voice_gateway.py", "stage": "stage/director.py"}  # the bridge is the Rust program, started as its unit starts it
BRIDGE = ["/bin/bash", str(BACKEND.parent / "tools" / "native" / "run.sh"), "velody-bridge"]
# the gateway being ported, as tools/native/build.sh leaves it; it is installed nowhere, and plays what it can so far
GATEWAY_BIN = BACKEND / "native" / "target" / "release" / "velody-gateway"
NATIVE_GATEWAY_PLAYS = ("ping", "refused")
# what each says in its log once it listens: a port that answers may be another process's
LISTENS = {"gateway": "velody gateway on ", "native-gateway": "velody gateway on ", "stage": "stage on :", "bridge": "velody bridge listening on "}
THIS_MACHINE = (None, "", "0.0.0.0", "::", "127.0.0.1", "::1", "localhost")
ENDS_WITH_STDIN = "PLAY_ENDS_WITH_STDIN"
SWEEP = """import os, shutil, sys, time
sys.stdin.read()
for _ in range(50):
    time.sleep(0.2)  # the servers end at the same moment and may still write
    shutil.rmtree(sys.argv[1], ignore_errors=True)
    if not os.path.exists(sys.argv[1]):
        break
"""


def serve(his_home: str, script: str) -> None:
    closed = tuple({os.path.realpath(home) + os.sep for home in (his_home, pwd.getpwuid(os.getuid()).pw_dir)})
    # what a server reads that may lie under his home: the code it is and runs on, and the home made for it
    opened = tuple(os.path.realpath(path) + os.sep for path in (BACKEND, sys.prefix, sys.base_prefix, site.getusersitepackages(), os.environ["HOME"]))

    def shut(event, args):
        if event in ("open", "sqlite3.connect"):
            if isinstance(args[0], (str, bytes, os.PathLike)):
                path = os.path.realpath(os.fsdecode(args[0]))
                if path.startswith(closed) and not path.startswith(opened):
                    raise PermissionError(f"a server under test opens nothing of his: {path}")
        elif event == "socket.sendmsg" and args[1] is None:
            return  # on a line that stands, which no server here can have opened: asyncio writes a buffer that had filled up so
        elif event in ("socket.connect", "socket.sendto", "socket.sendmsg"):
            raise ConnectionRefusedError("a server under test calls nobody")
        elif event in ("socket.getaddrinfo", "socket.gethostbyname", "socket.gethostbyaddr"):
            host = args[0].decode() if isinstance(args[0], bytes) else args[0]
            if host not in THIS_MACHINE:
                raise socket.gaierror("a server under test looks up no other machine")
        elif event in ("subprocess.Popen", "os.system", "os.posix_spawn", "os.spawn", "os.fork", "os.forkpty", "os.exec"):
            raise FileNotFoundError("a server under test starts no program")
    sys.addaudithook(shut)
    sys.path.insert(0, str((BACKEND / script).parent))
    sys.argv = [script]
    if os.environ.get(ENDS_WITH_STDIN):
        threading.Thread(target=end_with_stdin, daemon=True).start()
    runpy.run_path(str(BACKEND / script), run_name="__main__")


def end_with_stdin() -> None:
    """The test holds the other end: when it is gone, whatever killed it, so is this server."""
    while os.read(0, 4096):
        pass
    os._exit(0)


class Server:
    """One Python server, with a home that holds what the conversations expect of it."""

    def __init__(self, kind: str, token: str, folder: str):
        self.kind, self.port, self.process = kind, 0, None
        self.home = Path(tempfile.mkdtemp(dir=folder))
        shutil.copytree(PLAY / "home", self.home / ".local/share/velody")
        (self.home / ".config/velody").mkdir(parents=True)
        (self.home / ".config/velody/gateway.token").write_text(token + "\n")

    def start(self) -> None:
        keep = self.port  # after a restart it is found where it was
        for _ in range(8):
            if not keep:
                with socket.socket() as s:
                    s.bind(("127.0.0.1", 0))
                    self.port = s.getsockname()[1]
            env = {"HOME": str(self.home), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "PYTHONUSERBASE": site.getuserbase(), "PYTHONDONTWRITEBYTECODE": "1",
                   "CUE_DATA": str(self.home / "stage"), "CUE_PORT": str(self.port), "VELODY_GATEWAY_PORT": str(self.port),
                   "VELODY_STAGE_WS": "ws://127.0.0.1:9/control", "VELODY_HOST": "127.0.0.1", "VELODY_PORT": str(self.port), ENDS_WITH_STDIN: "1"}
            if self.kind == "native-gateway":
                command = [str(GATEWAY_BIN)]  # like the bridge, no audit hook watches it
            else:
                command = BRIDGE if self.kind == "bridge" else [sys.executable, __file__, "--serve", str(Path.home()), SCRIPTS[self.kind]]
            if self.kind == "bridge":
                # No audit hook watches a program: its rex is a stand-in before any other on the PATH, and its dependencies are a port nobody has.
                (self.home / "bin").mkdir(exist_ok=True)
                rex = self.home / "bin" / "rex"
                rex.write_text("#!/bin/sh\necho '{\"sessions\": []}'\n")
                rex.chmod(0o755)
                with socket.socket() as s:
                    s.bind(("127.0.0.1", 0))
                    away = f"http://127.0.0.1:{s.getsockname()[1]}"
                env.update(PATH=f"{self.home}/bin:/usr/bin:/bin", VELODY_LLM_HEALTH=f"{away}/healthz", VELODY_VOICE_HEALTH=f"{away}/health", VELODY_TTS_URL=away,
                           VELODY_GATEWAY_HEALTH=f"{away}/health")
            with open(self.home / "server.log", "wb") as log:
                self.process = subprocess.Popen(command, cwd=BACKEND, env=env, stdin=subprocess.PIPE, stdout=log, stderr=log)
            deadline = time.monotonic() + 60
            while True:
                ended = self.process.poll() is not None
                said = (self.home / "server.log").read_text(errors="replace")
                if LISTENS[self.kind] in said:
                    return
                if ended or time.monotonic() > deadline:
                    break
                time.sleep(0.02)
            if "address already in use" not in said.lower():  # else another took the port meanwhile
                break
            self.kill()
            if keep:
                time.sleep(0.5)  # after a restart no other port will do: whoever took it may let it go
        raise RuntimeError(f"{self.kind} did not start: {said[-800:]}")

    def kill(self) -> None:
        if self.process:
            self.process.kill()
            self.process.wait()
            self.process.stdin.close()


QUEUE_BIN = BACKEND / "queue" / "target" / "debug" / "velody-queue"
STORE_DRIVE = BACKEND / "queue" / "target" / "debug" / "store-drive"
NOT_BUILT = f"the queue is not built: {QUEUE_BIN.relative_to(BACKEND.parent)} (cargo build --locked --bins in backend/queue)"
NO_GATEWAY = f"the native gateway is not built: {GATEWAY_BIN.relative_to(BACKEND.parent)} (tools/native/build.sh)"
NO_SKIP = os.environ.get("CONTRACT_PLAY_NO_SKIP") == "1"  # ci.yml says it: there a skip is a failure
PAYLOAD = b'{"made": "up"}\n'
PAYLOAD_HASH = hashlib.sha256(PAYLOAD).hexdigest()


class QueueServer:
    """The queue program built from this tree, one conversation in a home, a runtime folder and a unit
    prefix of its own (docs/job-queue.md 9.1). A restart keeps the home and the port, as a service
    restart does: the file is the state, so the restart conversation finds its key again."""

    def __init__(self, folder: str, token: str):
        self.port, self.process = 0, None
        self.home = Path(tempfile.mkdtemp(dir=folder))
        self.data = self.home / "queue"
        self.runtime = self.home / "runtime"
        self.prefix = "play-" + secrets.token_hex(3)
        self.queue_runtime = self.runtime / f"velody-queue-test-{self.prefix}"  # config.rs (runtime_folder)
        self.token_file = self.data / "gateway.token"
        self.data.mkdir()
        self.runtime.mkdir()
        self.token_file.write_text(token + "\n")
        self.log = self.home / "queue.log"
        self.ask: str | None = None

    def env(self) -> dict:
        return {"HOME": str(self.home), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "XDG_RUNTIME_DIR": str(self.runtime),
                "VELODY_QUEUE_HOME": str(self.data), "VELODY_QUEUE_PORT": str(self.port),
                "VELODY_GATEWAY_TOKEN_FILE": str(self.token_file), "VELODY_QUEUE_UNIT_PREFIX": self.prefix}

    def start(self) -> None:
        if self.process:  # after a restart it is found where it was
            self.process = None
        with socket.socket() as s:
            s.bind(("127.0.0.1", self.port or 0))
            self.port = self.port or s.getsockname()[1]
        with open(self.log, "wb") as log:
            self.process = subprocess.Popen([str(QUEUE_BIN)], cwd=BACKEND, env=self.env(), stdin=subprocess.PIPE, stdout=log, stderr=log)
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                break
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.2):
                    return
            except OSError:
                time.sleep(0.02)
        raise RuntimeError(f"velody-queue did not start: {self.log.read_text(errors='replace')[-800:]}")

    def awaiting_job(self) -> str:
        """The state of approve.json: a job in awaiting_user with a proposed effect whose payload is on
        the runtime folder (docs/job-queue.md 4.5, 7). The store door (`store-drive`) builds it while
        the service is down, as the judge's `build(d, "awaiting", ...)` does; the payload file is ours."""
        door = subprocess.Popen([str(STORE_DRIVE), str(self.data)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1,
                                env={"HOME": str(self.home), "PATH": "/usr/bin:/bin", "VELODY_QUEUE_UNIT_PREFIX": self.prefix})
        def cmd(**obj):
            door.stdin.write(json.dumps(obj) + "\n")
            door.stdin.flush()
            answer = json.loads(door.stdout.readline())
            if not answer.get("ok"):
                raise RuntimeError(f"the store door refused {obj.get('cmd')}: {answer}")
            return answer
        if json.loads(door.stdout.readline()).get("opened") != "ready":
            raise RuntimeError("the store door did not open")
        slots = [s["resource"] for s in cmd(cmd="startup")["slots"]]
        on = 1 if "gpu0" in slots and "gpu1" not in slots else 0
        admitted = cmd(cmd="admit", key="k-ask-1",
                       order={"kind": "file_task", "request": {"since": "2026-12-21", "until": "2026-12-27", "about": "gardening", "label": "this week"},
                              "title": "File task", "device": "demo-phone", "gpu": on, "match_key": "m-ask", "replaces": []})
        jid = admitted["id"]
        version = cmd(cmd="get", id=jid)["job"]["version"]
        cmd(cmd="apply", id=jid, v=version, event="start", args={"resource": f"gpu{on}"})
        version = cmd(cmd="get", id=jid)["job"]["version"]
        cmd(cmd="apply", id=jid, v=version, event="exit_proposal",
            args={"attempt": 1, "effects": [{"n": 1, "payload_hash": PAYLOAD_HASH, "receiver": "file_task", "keyed": True}]})
        door.stdin.close()
        door.wait(30)
        payload = self.queue_runtime / jid / "payload" / "effect-1.json"
        payload.parent.mkdir(parents=True, mode=0o700)
        payload.write_bytes(PAYLOAD)
        payload.chmod(0o600)
        self.ask = jid
        return jid

    def kill(self) -> None:
        if self.process:
            self.process.kill()
            self.process.wait()
            self.process.stdin.close()
            self.process = None


class QueueStreamCutTest(unittest.TestCase):
    """`cut()` is the end of the line as the other side sees it. A listener of its own sends one frame,
    then waits for the end of the line after `cut()`: a beat of the stream 3 s later would mean the
    runner's `drop` left the line open."""

    def test_cut_ends_the_line(self) -> None:
        QueueStream = runpy.run_path(str(PLAY / "__main__.py"))["QueueStream"]
        serve = socket.socket()
        serve.bind(("127.0.0.1", 0))
        serve.listen(1)
        seen = []

        def listener() -> None:
            conn, _ = serve.accept()
            serve.close()
            conn.recv(65536)  # the request head

            def chunk(body: bytes) -> bytes:
                return f"{len(body):x}\r\n".encode() + body + b"\r\n"

            conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n"
                         b"Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
            conn.sendall(chunk(b'data: {"a": 1}\r\n\r\n'))
            end, got_end = time.monotonic() + 3, False
            while time.monotonic() < end:
                try:
                    conn.settimeout(max(0.05, end - time.monotonic()))
                    if not conn.recv(65536):
                        got_end = True  # the end of the line: nothing more will come
                        break
                except (socket.timeout, TimeoutError):
                    continue  # the wait went by: the line stands open
                except OSError:
                    got_end = True  # a reset is also an end
                    break
            seen.append("end" if got_end else "open")
            conn.close()

        watcher = threading.Thread(target=listener, daemon=True)
        watcher.start()
        stream = QueueStream(f"127.0.0.1:{serve.getsockname()[1]}",
                             {"method": "GET", "path": "/news", "body": b"", "headers": {"Content-Length": "0"}})
        self.assertEqual("data", stream.next(2)[0])
        stream.cut()
        watcher.join(5)
        self.assertEqual(["end"], seen)


class NativeGatewayTest(unittest.TestCase):
    def setUp(self) -> None:
        if not GATEWAY_BIN.is_file():
            if NO_SKIP:
                self.fail(NO_GATEWAY)
            self.skipTest(NO_GATEWAY)
        self.folder = tempfile.mkdtemp(prefix="velody-play-")
        self.addCleanup(shutil.rmtree, self.folder, ignore_errors=True)
        self.token = secrets.token_hex(16)

    def started(self, kind: str) -> Server:
        server = Server(kind, self.token, self.folder)
        self.addCleanup(server.kill)
        server.start()
        return server

    def test_plays_what_it_can(self) -> None:
        server = self.started("native-gateway")
        for name in NATIVE_GATEWAY_PLAYS:
            with self.subTest(name):
                done = subprocess.run([sys.executable, str(PLAY), f"127.0.0.1:{server.port}", "phone", str(PLAY / "conversations/phone" / f"{name}.json"),
                                       "--token", self.token], capture_output=True, text=True, timeout=90)
                self.assertEqual(done.returncode, 0, done.stdout + done.stderr)

    def test_greets_a_phone_and_ends_as_the_python_one_does(self) -> None:
        """The greeting is what the phone decides by: its version moves with each release. Neither handles SIGTERM: the process is ended
        at once, and the phone's line is cut without a close frame."""
        ends = {}
        for kind in ("gateway", "native-gateway"):
            server = self.started(kind)
            with connect(f"ws://127.0.0.1:{server.port}/v1/voice?token={self.token}", proxy=None) as phone:
                greeting = [{**json.loads(phone.recv(timeout=5)), "session": None} for _ in range(2)]
                asked = time.monotonic()
                server.process.send_signal(signal.SIGTERM)
                code = server.process.wait(timeout=10)
                took = time.monotonic() - asked
                with self.assertRaises(ConnectionClosed) as cut:
                    phone.recv(timeout=5)
            ends[kind] = (greeting, code, cut.exception.rcvd, took)
        python, native = ends["gateway"], ends["native-gateway"]
        native_greeting = [dict(message) for message in native[0]]
        self.assertIs(native_greeting[0].pop("android_tools"), True)
        self.assertNotIn("android_tools", python[0][0])
        self.assertEqual(native_greeting, python[0])
        self.assertEqual(native[1:3], python[1:3])
        self.assertLess(native[3], python[3] + 1.0)


class ContractPlayTest(unittest.TestCase):
    def test_every_conversation(self) -> None:
        files = sorted(PLAY.glob("conversations/*/*.json"))
        self.assertTrue(files)
        server_of = runpy.run_path(str(PLAY / "__main__.py"))["SERVER_OF"]
        folder = tempfile.mkdtemp(prefix="velody-play-")  # every home is in it
        # it goes when this process is gone, however it went: the pipe to the sweeper ends then
        sweeper = subprocess.Popen([sys.executable, "-c", SWEEP, folder], stdin=subprocess.PIPE, start_new_session=True)
        self.addCleanup(sweeper.communicate)
        token = secrets.token_hex(16)
        servers: dict = {}  # a kind that is shared, or the file that has its server alone
        of_file: dict = {}
        for file in files:
            document = json.loads(file.read_text())
            kind = server_of[file.parent.name]
            if kind == "queue":
                built = QUEUE_BIN.is_file() and STORE_DRIVE.is_file()
                server = None if not built else servers.setdefault(file, QueueServer(folder, token))
                if server is not None:
                    self.addCleanup(server.kill)
                    if file.name == "approve.json":
                        server.awaiting_job()
            else:
                key = file if document.get("alone") or any("restart" in step for step in document["steps"]) else kind
                server = servers.get(key) or servers.setdefault(key, Server(kind, token, folder))
                self.addCleanup(server.kill)
            of_file[file] = server

        def play(file: Path) -> tuple[int, str]:
            server = of_file[file]
            if server is None:
                return -1, NOT_BUILT
            up[id(server)].result()  # its conversations begin when it is up, whatever the others still need
            command = [sys.executable, str(PLAY), f"127.0.0.1:{server.port}", file.parent.name, str(file), "--token", token]
            if isinstance(server, QueueServer) and file.name == "approve.json":
                command += ["--known", f"ask={server.ask}", "--known", f"hash={PAYLOAD_HASH}"]
            with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as runner:
                patience = threading.Timer(90, runner.kill)  # the runner itself gives up after 60 s
                patience.start()
                said = []
                for line in runner.stdout:
                    said.append(line)
                    if line == "restart\n":
                        server.kill()
                        server.start()
                        runner.stdin.write("\n")
                        runner.stdin.flush()
                runner.wait()
                patience.cancel()
            return runner.returncode, "".join(said)

        with ThreadPoolExecutor(len(servers)) as boot, ThreadPoolExecutor(12) as pool:
            up = {id(server): boot.submit(server.start) for server in servers.values()}
            for file, (code, said) in zip(files, pool.map(play, files)):
                with self.subTest(f"{file.parent.name}/{file.stem}"):
                    if code == -1 and NO_SKIP:  # ci.yml: the queue is built before this runs, so a skip is a failure
                        self.fail(NOT_BUILT)
                    if code == -1:
                        self.skipTest(said)
                    self.assertEqual(code, 0, said)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--serve"]:
        serve(*sys.argv[2:4])
    else:
        unittest.main()
