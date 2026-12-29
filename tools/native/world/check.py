"""The sealed made-up world that guards what the Rust asks of the outside (README.md beside this file).

python3 tools/native/world/check.py [SLICE ...]     replay the kept cases against the Rust of this tree; no product Python
... --renew [SLICE ...]                             keep what the Rust does now, and show the difference
... --record SLICE CASES                            keep from today's Python what notices a change
... --judge SLICE CASES [only=a,b recorded vary=N seen=N]    today's Python against the Rust, every case
... --cheats SLICE                                  each fault of slices/SLICE_cheats.json must turn the replay red
... --selftest                                      nothing gets out; clock, certificates, programs, protocols
"""

import json
import os
import pwd
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
TREE = HERE.parents[2]
NATIVE = TREE / "backend/native"
PYTHON = "/usr/bin/python3"
SEAL = ["/usr/bin/unshare", "-rnmpf", "--mount-proc", "--kill-child", "--"]
# The real programs a slice may start; everything else it starts is made up by its case or not there.
TOOLS = ("sh", "env", "cat", "sleep", "true", "false", "ffmpeg", "ffprobe")


def namespaces():
    """A runner that cannot seal judges nothing, and that is a failure: never a pass, never a skip."""
    probe = [*SEAL, "/bin/sh", "-ec", "mount -t tmpfs none /mnt; /usr/sbin/ip link set lo up"]
    try:
        done = subprocess.run(probe, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=30)
        why = done.stderr.strip() if done.returncode else ""
    except OSError as error:
        why = str(error)
    if why:
        sys.exit(
            "world: FAILED, nothing was judged: this machine cannot make user, network and mount namespaces.\n"
            "A runner needs unshare and mount (util-linux), ip (iproute2) and kernel.apparmor_restrict_unprivileged_userns=0.\n" + why
        )


def slices_of(words):
    """The slices a run judges: the one named for --judge and --record, else those named, else every slice with kept cases."""
    if words[0] in ("--judge", "--record"):
        return [words[1]]
    if words[0] == "--selftest":
        return []
    named = [word for word in words[1:] if not word.startswith("seen=")]
    return named or [at.stem for at in (NATIVE / "velody-world-door/cases").glob("*.jsonl")]


def builds_of(slice_name):
    """What else than the door a slice's cases start: its adapter's line ``BUILDS = [["folder", "program"]]``."""
    adapter = (HERE / "slices" / f"{slice_name}.py").read_text()
    line = re.search(r"^BUILDS = (\[.*\])$", adapter, re.M)
    return [tuple(build) for build in json.loads(line[1])] if line else []


def originals(room, slice_name):
    """Read retired Python only from its verified parent. Never put it back in the product tree."""
    import judge

    parts = tomllib.loads((NATIVE / "ported.toml").read_text())
    for module in judge.named_in(slice_name, "MODULES"):
        part = parts[module]
        pins = set(part.get("retired_functions", {}).values())
        if "retired" in part:
            pins.add(part["retired"])
        if not pins:
            continue
        path = Path(part.get("file", f"backend/{module}.py"))
        if not path.is_relative_to("backend") or ".." in path.parts or path.suffix != ".py" or len(pins) != 1:
            raise ValueError(f"no single original source for {module}")
        pin = pins.pop()
        if not re.fullmatch("[0-9a-f]{40}", pin):
            raise ValueError(f"not a pinned revision for {module}")
        original = room / "original" / path
        original.parent.mkdir(parents=True, exist_ok=True)
        with original.open("xb") as out:
            subprocess.run(["git", "cat-file", "blob", f"{pin}:{path}"], cwd=TREE, stdin=subprocess.DEVNULL, stdout=out, check=True, timeout=30)
        original.chmod(0o444)
        print(f"{module}: comparing {pin}:{path}", flush=True)


def sealed(words):
    """Builds what needs the machine (cargo, cc), then runs ``words`` again inside the seal."""
    namespaces()
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "velody-world-door"], cwd=NATIVE, stdin=subprocess.DEVNULL, check=True, timeout=1800)
    if words[0] in ("--record", "--judge"):  # the old side loads the native module, whose name covers every Rust source
        subprocess.run([str(TREE / "tools/native/build.sh")], stdin=subprocess.DEVNULL, check=True, timeout=1800)
    for folder, name in sorted({build for slice_name in slices_of(words) for build in builds_of(slice_name)}):
        subprocess.run(["cargo", "build", "--release", "--locked", "--bin", name], cwd=TREE / folder, stdin=subprocess.DEVNULL, check=True, timeout=1800)
    with tempfile.TemporaryDirectory(prefix="world.", dir="/tmp") as name:
        room = Path(name)
        built = Path(os.environ.get("CARGO_TARGET_DIR", NATIVE / "target")) / "release/velody-world-door"
        shutil.copy(built, room / "door")
        subprocess.run(["cc", "-shared", "-fPIC", "-O2", str(HERE / "clock.c"), "-o", str(room / "clock.so"), "-ldl", "-pthread"], stdin=subprocess.DEVNULL, check=True, timeout=120)
        (room / "tools").mkdir()
        for tool in TOOLS:
            if found := shutil.which(tool, path="/usr/bin:/bin"):
                (room / "tools" / tool).symlink_to(found)
        if "connectors" in slices_of(words):
            # The Rust file reader uses these filters on stdin instead of Python's bz2 and lzma modules.
            for tool in ("bzip2", "xz"):
                program = Path("/usr/bin") / tool
                if not program.is_file() or not os.access(program, os.X_OK):
                    sys.exit(f"world: missing archive reader {tool}")
                (room / "tools" / tool).symlink_to(program)
        if words[0] in ("--record", "--judge"):  # the cases may lie anywhere; inside, only the tree and the room are to be seen
            shutil.copy(words[2], room / "cases.jsonl")
            originals(room, words[1])
        if words[0] == "--selftest":
            subprocess.run(["rustc", "-O", "--edition", "2024", "-o", str(room / "clockrs"), str(HERE / "probes/clock.rs")], stdin=subprocess.DEVNULL, check=True, timeout=300)
        env = {"PATH": "/usr/bin:/usr/sbin:/bin", "LANG": "C.UTF-8", "TMPDIR": name, "PYTHONDONTWRITEBYTECODE": "1"}
        if words[0] in ("--record", "--judge") and (python := os.environ.get("VELODY_WORLD_PYTHON")):
            env["VELODY_WORLD_PYTHON"] = os.path.abspath(python)
        home = pwd.getpwuid(os.getuid()).pw_dir
        inside = [*SEAL, PYTHON, "-B", str(Path(__file__).resolve()), "--sealed", name, home, *words]
        # Recording tries every change of the Python: minutes, and more for a large slice.
        return subprocess.run(inside, env=env, stdin=subprocess.DEVNULL, timeout=3000).returncode


def recording_python(room):
    """Expose just the selected environment read-only in the run's room, before the sides hide every home."""
    python = Path(os.environ.get("VELODY_WORLD_PYTHON", PYTHON))
    if not python.is_file() or not os.access(python, os.X_OK):
        sys.exit(f"world: no executable recording Python at {python}")
    prefix = python.parent.parent
    if python.parent.name != "bin" or not (prefix / "pyvenv.cfg").is_file():
        return str(python)
    mounted = room / "python"
    mounted.mkdir()
    subprocess.run(["/usr/bin/mount", "--bind", "-o", "ro", str(prefix), str(mounted)], stdin=subprocess.DEVNULL, check=True, timeout=30)
    return str(mounted / "bin" / python.name)


def within(room, home, words):
    """Inside the seal."""
    if words[0] == "--selftest":
        import selftest

        return selftest.run(room, TREE, home)
    import judge

    world = judge.World(room, TREE)
    if words[0] in ("--record", "--judge"):
        world.python = recording_python(room)
        original = room / "original"
        if original.is_dir():
            subprocess.run(["/usr/bin/mount", "--bind", str(original), str(original)], stdin=subprocess.DEVNULL, check=True, timeout=30)
            subprocess.run(["/usr/bin/mount", "-o", "remount,bind,ro", str(original)], stdin=subprocess.DEVNULL, check=True, timeout=30)
    if words[0] == "--judge":
        return not judge.judge(world, words[1], room / "cases.jsonl", words[3:])
    if words[0] == "--record":
        import record

        return not record.record(world, words[1], room / "cases.jsonl")
    renew = words[0] == "--renew"
    names = [word for word in words[1:] if not word.startswith("seen=")]
    seen = next((int(word[5:]) for word in words if word.startswith("seen=")), 12)
    return not judge.replay(world, names, seen, renew)


def cheats(slice_name):
    """Proves that the kept cases can fail: puts each planted fault into the Rust, replays, expects RED, puts the file back."""
    faults = json.loads((HERE / "slices" / f"{slice_name}_cheats.json").read_text())
    missed = []
    for fault in faults:
        at = TREE / fault["file"]
        sound = at.read_text()
        if sound.count(fault["old"]) != 1:
            sys.exit(f"{fault['name']}: the text to change is not there exactly once in {fault['file']}")
        try:
            at.write_text(sound.replace(fault["old"], fault["new"]))
            done = subprocess.run([sys.executable, "-B", __file__, slice_name, "seen=1"], capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=1800)
        finally:
            at.write_text(sound)
        lines = done.stdout.splitlines()
        summary = next((line for line in lines if line.startswith(f"{slice_name}: ")), None)
        red = done.returncode != 0 and summary is not None and "verdict: RED" in lines  # a fault that does not build proves nothing
        print("red " if red else "MISSED", fault["name"], "|", summary or (lines + done.stderr.splitlines())[-5:])
        if not red:
            missed.append(fault["name"])
    print(f"cheats: {len(faults)} planted, {len(missed)} missed")
    return bool(missed)


def main():
    words = sys.argv[1:] or ["--replay"]
    if words[0] == "--sealed":
        sys.exit(within(Path(words[1]), Path(words[2]), words[3:]))
    if words[0] == "--cheats":
        sys.exit(cheats(words[1]))
    if words[0].startswith("seen=") or not words[0].startswith("--"):
        words = ["--replay", *words]
    sys.exit(sealed(words))


if __name__ == "__main__":
    main()
