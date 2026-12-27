"""No test reaches what the live server of this machine lives on, however it is started.

On 2026-12-27 a run of many test modules in one process emptied the folder of the live stage's pictures: a module had bound the stage to the
real home before the sandbox (`test_stage_sandbox`) could give it an empty one, and a test cleared up behind itself. From the import of this
module on, whatever writes below the live data, or connects to one of the live services, gets the error it would get from a disk that is
read-only and from a service that is not there. It is noted in REACHED, too, for the code under test may well swallow the error: `run.py`
counts it as a failure, and a run by `python3 -m unittest` says it at its end.

It holds for this process. A program that a test starts is not watched: give it a home of its own."""

import atexit
import os
import pwd
import sys

LIVE = tuple(f"{pwd.getpwuid(os.getuid()).pw_dir}/{folder}" for folder in (".local/share/velody", ".local/state/velody", ".config/velody"))  # whatever HOME says now
SERVICES = {8100, 8110, 8120, 8121, 8122, 8130, 8131, 8132, 8188, 8189, 8192, 10100}
LOOPBACK = ("127.0.0.1", "::1", "localhost")
PATHS = {"os.remove": 1, "os.rmdir": 1, "os.mkdir": 1, "os.truncate": 1, "os.utime": 1, "os.chmod": 1, "shutil.rmtree": 1, "os.rename": 2, "os.link": 2, "os.symlink": 2}  # event -> how many paths it begins with
FDS = {"os.remove": (1,), "os.rmdir": (1,), "os.mkdir": (2,), "os.utime": (3,), "os.chmod": (2,), "os.rename": (2, 3), "os.link": (2, 3), "os.symlink": (None, 2)}  # where the folder of a relative path stands
WRITES = os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC | os.O_APPEND
REACHED: list[str] = []
SAID: list[str] = []  # by run.py already


def _place() -> str:
    """The test, or else the code, that has done it."""
    frame, found = sys._getframe(2), ""
    while frame:
        name = frame.f_code.co_filename
        if "/backend/" in name and not name.endswith("/apart.py"):
            found = found or f"{os.path.basename(name)}:{frame.f_lineno}"
            if os.path.basename(name).startswith("test_"):
                return found if found.startswith(os.path.basename(name)) else f"{found} (from {os.path.basename(name)}:{frame.f_lineno})"
        frame = frame.f_back
    return found or "?"


def _live(path, folder=None) -> str:
    """The path when it lies in the live data, else ""."""
    if not isinstance(path, (str, bytes, os.PathLike)):
        return ""
    name = os.fsdecode(path)
    if not name.startswith("/") and isinstance(folder, int) and folder >= 0:
        name = f"{os.readlink(f'/proc/self/fd/{folder}')}/{name}"
    name = os.path.abspath(name)
    return name if any(name == live or name.startswith(live + "/") for live in LIVE) else ""


def _watch(event: str, args: tuple) -> None:
    if event == "open":
        if isinstance(args[2], int) and args[2] & WRITES and (name := _live(args[0])):
            _refuse(PermissionError, f"writes {name}")
    elif event in PATHS:
        for nth in range(PATHS[event]):
            at = (FDS.get(event) or (None,) * 2)[nth]
            if name := _live(args[nth], args[at] if at is not None and at < len(args) else None):
                _refuse(PermissionError, f"{event} {name}")
    elif event == "sqlite3.connect":
        base = os.fsdecode(args[0]) if isinstance(args[0], (str, bytes, os.PathLike)) else ""
        if "mode=ro" not in base and (name := _live(base.removeprefix("file:").partition("?")[0])):
            _refuse(PermissionError, f"opens the database {name}")
    elif event == "socket.connect" and isinstance(args[1], tuple) and args[1][0] in LOOPBACK and args[1][1] in SERVICES and os.environ.get("VELODY_LIVE_HARU") != "1":
        _refuse(ConnectionRefusedError, f"connects to the live service at {args[1][1]}")


def _refuse(kind: type[OSError], what: str) -> None:
    REACHED.append(f"{what} at {_place()}")
    raise kind(f"apart.py: a test {what}")


@atexit.register
def _say() -> None:
    for row in dict.fromkeys(REACHED):
        if row not in SAID:
            print(f"REACHED THE LIVE SERVER: {row}", file=sys.stderr)


sys.addaudithook(_watch)
