"""The queue's worker of a podcast (docs/job-queue.md 4.1, 8.3): ``python3 podcast.py <attempt folder>``. It reads ``order.json``,
keeps what it has made in the job's folder, and leaves ``result.json`` or ``failure.json``. It writes nothing anywhere else."""

from __future__ import annotations

import errno
import hashlib
import json
import os
import socket
import sys
import tempfile
from datetime import date, datetime, timedelta
from datetime import time as day_time
from pathlib import Path
from typing import TypeIs

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))  # before the folder of this file, where "podcast" is this file

import memory
import podcast
import roles

RETRYABLE = {"voices_failed", "ffmpeg_failed", "disk_full"}


class Failed(Exception):
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def write(path: Path, data: str) -> None:
    """A file that is there whole or not at all, and on the disk."""
    part = path.with_name(path.name + ".part")
    with part.open("w", encoding="utf-8") as file:
        os.fchmod(file.fileno(), 0o600)
        file.write(data)
        file.flush()
        os.fsync(file.fileno())
    part.replace(path)
    folder = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(folder)
    finally:
        os.close(folder)


def read(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def is_script(script) -> TypeIs[dict]:
    return (isinstance(script, dict) and isinstance(script.get("title"), str) and isinstance(script.get("topics"), list)
            and isinstance(script.get("lines"), list) and bool(script["lines"])
            and all(isinstance(line, list) and len(line) == 2 and line[0] in podcast.HOSTS.values() and isinstance(line[1], str) and line[1] for line in script["lines"]))


def material(request: dict) -> tuple[str, dict]:
    """What the archive holds of the days and the subject he named, and what that is called."""
    since = datetime.combine(date.fromisoformat(request["since"]), day_time()).timestamp()
    until = datetime.combine(date.fromisoformat(request["until"]) + timedelta(1), day_time()).timestamp()
    until = min(until, request.get("asked", until) + 1)  # what was said after he asked is not in it
    about = request.get("about", "")
    return f"{request.get('label', '')} {about}".strip(), memory.Memory().archive(since, until, about)


def disk_full(*folders: Path) -> bool:
    for folder in folders:
        stat = os.statvfs(folder)
        if stat.f_bavail * stat.f_frsize < 64 * 1024:
            return True
    return False


def make(attempt: Path, order: dict) -> dict:
    job_folder, revision = attempt.parent, order["revision"]
    episode = "velody-pod-" + hashlib.sha256(f"{order['job']}\n{revision}".encode()).hexdigest()[:32]
    episodes = Path(order["episode_dir"])
    out = episodes / f"{episode}.m4a"
    script_at = job_folder / f"script-{revision}.json"
    script = read(script_at)
    if not is_script(script):
        label, found = material(order["request"])
        if not found["talks"] and not found["tasks"]:
            raise Failed("nothing_to_tell")
        try:
            script = podcast.script(roles, label, found)
        except ValueError:
            raise Failed("no_lines") from None
        except OSError:  # a full disk, told as one by main; no model that answers is no OSError
            raise
        except Exception:
            raise Failed("writer_failed") from None
        write(script_at, json.dumps(script, ensure_ascii=False))
    made_at = job_folder / f"made-{revision}.json"
    made = read(made_at)
    if not (out.is_file() and isinstance(made, dict) and isinstance(made.get("duration_ms"), int)):
        episodes.mkdir(parents=True, mode=0o700, exist_ok=True)
        with tempfile.TemporaryDirectory() as folder:
            spoken = Path(folder) / "episode.wav"
            try:
                duration = podcast.speak(script["lines"], spoken, job_folder / "voice")
            except Exception:
                raise Failed("disk_full" if disk_full(job_folder, Path(folder)) else "voices_failed") from None
            made = {"duration_ms": duration}
            write(made_at, json.dumps(made))
            try:
                podcast.encode(spoken, out)
            except Exception as error:
                lacks = disk_full(episodes) or b"No space left" in (getattr(error, "stderr", None) or b"")
                raise Failed("disk_full" if lacks else "ffmpeg_failed") from None
    return {"id": episode, "title": script["title"], "artist": "벨로디", "duration_ms": made["duration_ms"], "topics": script["topics"]}


def tell_disk_full() -> None:
    """Design 4.6: the queue hears of a full disk by a datagram."""
    if runtime := os.environ.get("VELODY_QUEUE_RUNTIME_DIR"):
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as line:
                line.setblocking(False)
                line.sendto(b"disk_full", os.path.join(runtime, "disk-full.sock"))
        except OSError:
            pass


def main(attempt: Path) -> int:
    code = ""
    try:
        order = json.loads((attempt / "order.json").read_text(encoding="utf-8"))
        write(attempt / "result.json", json.dumps(make(attempt, order), ensure_ascii=False))
        return 0
    except Failed as failed:
        code = failed.code
    except OSError as error:
        code = "disk_full" if error.errno == errno.ENOSPC else ""
    except BaseException:  # guard: silent-except: the queue reads the code of the end, and the traceback could hold what he has said
        return 1
    if code == "disk_full":
        tell_disk_full()
    if code:
        try:
            write(attempt / "failure.json", json.dumps({"code": code}))
        except OSError:
            pass
    return 75 if code in RETRYABLE else 1


if __name__ == "__main__":
    sys.exit(main(Path(sys.argv[1])))
