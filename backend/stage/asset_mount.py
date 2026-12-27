"""Use configured NAS directories only through a verified CIFS mount handle."""

from contextlib import contextmanager
import os
from pathlib import Path

DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def mount_id(fd):
    with open(f"/proc/self/fdinfo/{fd}") as info:
        return next(line.split()[1] for line in info if line.startswith("mnt_id:"))


@contextmanager
def directory(path: Path, mount: Path, source: str):
    if not path.is_absolute() or not mount.is_absolute() or not path.is_relative_to(mount):
        raise OSError("asset directory must be under its NAS mount")
    parts = path.relative_to(mount).parts
    if not parts or ".." in parts:
        raise OSError("asset directory must be under its NAS mount")
    try:
        root = os.open(mount, DIRECTORY)
    except FileNotFoundError as why:
        raise OSError("NAS mount is unavailable") from why
    current = root
    try:
        expected = mount_id(root)
        with open("/proc/self/mountinfo") as info:
            for row in info:
                before, after = row.split(" - ", 1)
                fields = before.split()
                kind, remote, super_options = after.split(" ", 2)
                if fields[0] == expected and fields[4] == str(mount) and kind == "cifs" and remote == source and "rw" in fields[5].split(",") and "rw" in super_options.strip().split(","):
                    break
            else:
                raise OSError("expected writable CIFS asset mount is unavailable")
        for part in parts:
            try:
                child = os.open(part, DIRECTORY, dir_fd=current)
            except FileNotFoundError as why:
                raise OSError("NAS texture directory is unavailable") from why
            if current != root:
                os.close(current)
            current = child
            if mount_id(current) != expected:
                raise OSError("asset directory crossed its mount boundary")
        yield current
    finally:
        if current != root:
            os.close(current)
        os.close(root)
