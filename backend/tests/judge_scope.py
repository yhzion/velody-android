"""Run one black-box judge in an empty home with a private loopback and bounded children."""

import os
import re
import selectors
import shlex
import signal
import subprocess
import tempfile
import time
import tomllib
from pathlib import Path

CONTRACT_VERSION = 1
_BACKEND = Path(__file__).resolve().parents[1]
_QUEUE = _BACKEND / "queue"
_JUDGES = _QUEUE / "tests/judge"
_QUEUE_PROGRAMS = {"QUEUE_BIN": "velody-queue", "STORE_DRIVE": "store-drive"}

LIMIT_S = 600
MEMORY = "8G"
OUTPUT_LIMIT = 256 * 1024  # bytes per judge, including stderr; never grade a truncated transcript
# Use the system interpreter (including its jsonschema), never the invoking user's
# interpreter or packages. Manager commands are deliberately absent from PATH.
PYTHON = "/usr/bin/python3"
IP = "/usr/sbin/ip"
TOOLS = (
    PYTHON,
    "/usr/bin/env",
    "/usr/bin/sh",
    "/usr/bin/bash",
    "/usr/bin/ss",
    IP,
    "/usr/bin/true",
    "/usr/bin/unshare",
    "/usr/bin/mount",
    "/usr/bin/umount",
    "/usr/bin/strace",
    "/usr/bin/setpriv",
    "/usr/bin/sleep",
)


def _settings(settings: dict[str, str], native: bool) -> dict[str, str]:
    """Copy only checked judge inputs, never a caller's process environment."""
    checked = {}
    for key, value in settings.items():
        if type(key) is not str or type(value) is not str or not value or not value.isprintable():
            raise ValueError("expected a nonempty printable judge setting")
        if not native and key in _QUEUE_PROGRAMS:
            # Queue judges split these as command lines. Allow one quoted path, not a wrapper or flags.
            words = shlex.split(value)
            valid = len(words) == 1 and Path(words[0]).is_absolute() and Path(words[0]).name == _QUEUE_PROGRAMS[key]
        elif native and key in ("BRIDGE_BIN", "STAGE_BIN", "OUT_DOOR"):
            valid = Path(value).is_absolute()
        elif native and key in ("BRIDGE_REPO", "BRIDGE_TREE", "STAGE_REPO", "VELODY_ROOT"):
            valid = value == str(_BACKEND.parent)
        elif native and key == "ROWS":
            valid = re.fullmatch(r"R[0-9]{2}(,R[0-9]{2})*", value) is not None
        elif native and key == "OUT_JOBS":
            valid = value == "3"
        else:
            raise ValueError(f"unsupported judge setting: {key!r}")
        if not valid:
            raise ValueError(f"invalid judge setting: {key}")
        checked[key] = value
    return checked


def build_tools(root: Path, tools: Path, crate: Path) -> dict[str, str]:
    """Only the startup judge builds variants of a test in a scratch tree."""
    rustup = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    channel = tomllib.loads((crate / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    toolchain = rustup / "toolchains" / f"{channel}-x86_64-unknown-linux-gnu" / "bin"
    for name in ("cargo", "rustc", "rustdoc"):
        binary = toolchain / name
        if not binary.is_file():
            raise FileNotFoundError(f"install Rust {channel}: missing {binary}")
        (tools / name).symlink_to(binary)
    for name in "cc gcc ld as ar ranlib nm objcopy make pkg-config sed grep awk uname mkdir rm cp ln touch install cut basename dirname date".split():
        (tools / name).symlink_to(Path("/usr/bin") / name)
    cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry"
    cargo = root / "cargo"
    (cargo / "registry").mkdir(parents=True)
    for name in ("index", "cache"):
        (cargo / "registry" / name).symlink_to((cache / name).absolute())
    return {"CARGO_HOME": str(cargo), "CARGO_NET_OFFLINE": "true", "CARGO_BUILD_JOBS": "3", "CARGO_TARGET_DIR": str(root / "target")}


def _capture(call: list[str], env: dict[str, str], home: str) -> tuple[int, str]:
    # Bound the launcher and inherited pipes too, not just the program inside timeout(1).
    limit = LIMIT_S + 30
    deadline = time.monotonic() + limit
    out, err = bytearray(), bytearray()
    with selectors.DefaultSelector() as pipes:
        child = subprocess.Popen(call, cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        try:
            pipes.register(child.stdout, selectors.EVENT_READ, out)
            pipes.register(child.stderr, selectors.EVENT_READ, err)
            while pipes.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise subprocess.TimeoutExpired(call, limit)
                for key, _ in pipes.select(remaining):
                    data = os.read(key.fd, 65536)
                    if not data:
                        pipes.unregister(key.fd)
                    elif len(out) + len(err) + len(data) > OUTPUT_LIMIT:
                        raise ChildProcessError(f"judge output exceeded {OUTPUT_LIMIT} bytes")
                    else:
                        key.data.extend(data)
            code = child.wait(timeout=max(0, deadline - time.monotonic()))
        finally:
            child.stdout.close()
            child.stderr.close()
            if child.returncode is None:
                # Only our own new session's group, while its leader is still unreaped. Never look up PIDs by name.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait(timeout=5)
    # The first process of a namespace ignores TERM, so timeout(1) has to kill it and answers 137 instead of 124.
    if code == 124 or (code == 137 and time.monotonic() >= deadline - 30):
        raise subprocess.TimeoutExpired(call, LIMIT_S)
    if err:
        raise ChildProcessError(f"exit {code}, unexpected stderr: {err[-400:].decode('utf-8', 'replace')}")
    return code, out.decode("utf-8")


# Check the namespace before touching lo. Use netlink, not the host's view in /sys.
# Exec the actual judge so signals and exit status don't go through another supervisor.
_NETWORK = """\
import json, os, subprocess, sys

if os.readlink('/proc/self/ns/net') == sys.argv[1]:
    sys.exit('judge did not enter a private network namespace')
ip = sys.argv[2]
subprocess.run([ip, 'link', 'set', 'lo', 'up'], check=True)
links = json.loads(subprocess.check_output([ip, '-j', 'link', 'show']))
if len(links) != 1 or links[0]['ifname'] != 'lo' or 'UP' not in links[0]['flags']:
    sys.exit('judge needs exactly one interface: lo, up')
os.execv(sys.argv[3], sys.argv[3:])
"""


def isolated(script: Path, args, settings: dict[str, str], *, manager: bool = False, build: Path | None = None, native: bool = False) -> tuple[int, str]:
    if manager and (native or script not in (_JUDGES / "running.py", _JUDGES / "restore.py")):
        raise ValueError("manager access is only for the queue running and restore judges")
    if build is not None and (native or script != _JUDGES / "startup.py" or build != _QUEUE):
        raise ValueError("only the queue startup judge can build the queue crate")
    if not script.is_file() or script.is_symlink():
        raise FileNotFoundError(f"missing regular judge: {script}")
    if (manager or build is not None) and script.resolve() != script:
        raise ValueError("expected a canonical queue judge path")
    env = _settings(settings, native)
    with tempfile.TemporaryDirectory(prefix="judge-", dir="/var/tmp") as directory:
        root = Path(directory)
        home, tools, runtime = (root / name for name in ("home", "bin", "run"))
        for folder in (home, tools, runtime):
            folder.mkdir(mode=0o700)
        for tool in TOOLS:
            (tools / Path(tool).name).symlink_to(tool)
        user_runtime = f"/run/user/{os.getuid()}"
        launcher = {"PATH": str(tools), "LC_ALL": "C.UTF-8", "HOME": str(home), "XDG_RUNTIME_DIR": user_runtime}
        env.update(launcher)
        if not manager:
            env["XDG_RUNTIME_DIR"] = str(runtime)
        python = PYTHON
        if build is not None:
            env.update(build_tools(root, tools, build))
        if native:
            for name in "git tar openssl touch realpath dirname cat head tr nice gzip ls".split():
                (tools / name).symlink_to(Path("/usr/bin") / name)
            env.update(OPENBLAS_NUM_THREADS="1", OMP_NUM_THREADS="1", GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")
            python = os.environ.get("VELODY_JUDGE_PYTHON", PYTHON)
            if not Path(python).is_absolute() or not Path(python).is_file():
                raise ValueError("VELODY_JUDGE_PYTHON must name an absolute interpreter")

        call = [
            "/usr/bin/systemd-run",
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            f"MemoryMax={MEMORY}",
            "-p",
            "MemorySwapMax=0",
            "-p",
            f"RuntimeMaxSec={LIMIT_S + 30}",
            "/usr/bin/timeout",
            "--kill-after=20",
            str(LIMIT_S),
            "/usr/bin/env",
            "-i",
            *(f"{key}={value}" for key, value in env.items()),
            "/usr/bin/unshare",
            "--user",
            "--map-current-user",
            "--net",
            "--keep-caps",
        ]
        # The manager tests track their registered transient units by their actual host identities.
        if not manager:
            call += ["--pid", "--fork", "--mount-proc", "--kill-child"]
        call += ["--", PYTHON, "-I", "-B", "-S", "-c", _NETWORK, os.readlink("/proc/self/ns/net"), IP]
        # Only loopback setup needs capabilities. Inheriting DAC_OVERRIDE would make read-only fixtures writable.
        call += ["/usr/bin/setpriv", "--bounding-set=-all", "--inh-caps=-all", "--ambient-caps=-all", "--no-new-privs", "--"]
        call += [python, "-I", "-B", str(script), *args]
        return _capture(call, launcher, str(home))
