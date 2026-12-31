"""The twin: the old server and the new one, each whole in a sealed world of its own, given the same scene; what they send, ask,
start and leave is compared (README.md beside this file).

python3 tools/native/twin/run.py [SCENE ...]     today's Python against itself; SCENE: a name or number in scenes/, none: all
... --rust [SCENE ...]                           today's Python against the Rust gateway of this tree (today's stage)
... --rust-stage [SCENE ...]                     the scenes with a stage: today's gateway with the Rust stage; with --rust, both new
... --cheats [SCENE ...]                         every planted fault of cheats.json must be noticed
... --times N                                    so many runs in a row, all of which must hold
... --keep DIR                                   keep the records and logs there
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
TREE = HERE.parents[2]
BACKEND = TREE / "backend"
WORLD = (HERE.parent / "world").resolve()
sys.path.insert(0, str(WORLD))

from check import SEAL, namespaces  # noqa: E402  (the world's)

PYTHON = "/usr/bin/python3"
TOOLS = ("sh", "env", "cat", "sleep", "true", "false")
SIDE_S = 300  # one side of one scene, at the very most


def arguments(words: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="run.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("scenes", nargs="*")
    parser.add_argument("--rust", action="store_true")
    parser.add_argument("--rust-stage", action="store_true")
    parser.add_argument("--cheats", action="store_true")
    parser.add_argument("--times", type=int, default=1)
    parser.add_argument("--keep")
    return parser.parse_args(words)


def scenes(wanted: list[str]) -> list[Path]:
    every = sorted((HERE / "scenes").glob("*.json"))
    if not wanted:
        return every
    found = []
    for word in wanted:
        one = [at for at in every if at.stem == word or at.stem.split("-")[0].lstrip("0") == word.lstrip("0")]
        if not one:
            sys.exit(f"no scene {word} in {HERE / 'scenes'}")
        found += one
    return found


def rust_of(options: argparse.Namespace) -> list[str]:
    """The servers of the new side that are the Rust programs."""
    return ["gateway"] * options.rust + ["stage"] * options.rust_stage


def build(room: Path, rust: list[str], installed: Path) -> None:
    """What needs the machine: the made-up clock, and the programs the servers under test are made of."""
    subprocess.run(
        ["cc", "-shared", "-fPIC", "-O2", str(WORLD / "clock.c"), "-o", str(room / "clock.so"), "-ldl", "-pthread"],
        stdin=subprocess.DEVNULL,
        check=True,
        timeout=120,
    )
    (room / "tools").mkdir()
    for tool in TOOLS:
        if found := shutil.which(tool, path="/usr/bin:/bin"):
            (room / "tools" / tool).symlink_to(found)
    loader = [sys.executable, "-B", str(BACKEND / "velody_native.py")]
    about = subprocess.run(loader, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=60).stdout.strip()
    release = BACKEND / ".native" / about[:16]
    workers = ["velody-work"] if "gateway" in rust else []
    if rust:  # Both stage and the gateway's worker can start this sibling.
        workers.append("velody-eyes")
    if any(not (release / name).is_file() for name in ("velody_native.abi3.so", *workers)):
        subprocess.run([str(TREE / "tools/native/build.sh")], stdin=subprocess.DEVNULL, check=True, timeout=1800)
    for worker in workers:
        shutil.copy(release / worker, installed / worker)
    native = BACKEND / "native"
    for server in rust:
        subprocess.run(["cargo", "build", "--release", "--locked", "-p", f"velody-{server}"], cwd=native, stdin=subprocess.DEVNULL, check=True, timeout=1800)
        target = native / os.environ.get("CARGO_TARGET_DIR", "target")
        program = installed / f"velody-{server}"
        shutil.copy(target / "release" / program.name, program)
        (room / program.name).symlink_to(program)


def outside_the_seal(options: argparse.Namespace, words: list[str]) -> int:
    namespaces()
    # Keep one immutable copy per run, under backend like an installed program even with an external Cargo target.
    with tempfile.TemporaryDirectory(prefix="twin.", dir="/tmp") as name, tempfile.TemporaryDirectory(prefix=".twin.", dir=BACKEND) as installed:
        room = Path(name)
        build(room, rust_of(options), Path(installed))
        env = {"PATH": "/usr/bin:/usr/sbin:/bin", "LANG": "C.UTF-8", "TMPDIR": name, "PYTHONDONTWRITEBYTECODE": "1"}
        env |= {key: value for key, value in os.environ.items() if key == "VELODY_JUDGE_PYTHON"}
        inside = [*SEAL, PYTHON, "-B", str(Path(__file__).resolve()), "--sealed", name, *words]
        asked = len(json.loads((HERE / "cheats.json").read_text())) + 1 if options.cheats else len(scenes(options.scenes)) * options.times
        limit = 120 + 2 * SIDE_S * asked  # each may be played twice, when the two part in time
        try:
            return subprocess.run(inside, env=env, stdin=subprocess.DEVNULL, timeout=limit).returncode
        finally:
            if options.keep and (room / "runs").is_dir():
                shutil.copytree(room / "runs", options.keep, dirs_exist_ok=True)


# ---- inside the seal


def side(room: Path, own: Path, backend: Path, rust: str, scene: Path) -> subprocess.Popen:
    """One server playing ``scene`` in network, mount and process spaces of its own."""
    home = room / "home-world"
    own.mkdir(parents=True)
    command = [
        "/usr/bin/unshare",
        "-nmpf",
        "--mount-proc",
        "--kill-child",
        "--",
        PYTHON,
        "-B",
        str(WORLD / "world.py"),
        str(home),
        str(room),
        str(TREE),
        str(WORLD),
        "--",
        PYTHON,
        "-B",
        str(HERE / "server_side.py"),
        str(home),
        str(room),
        str(own),
        str(backend),
        rust,
        str(scene),
    ]
    with (own / "side.log").open("wb") as log:
        return subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log)


def play(room: Path, scene: Path, round_: str, new: tuple[Path, str]) -> list[dict]:
    """The two records of one scene: old, new."""
    sides = [(BACKEND, "-"), new]
    folders = [room / "runs" / f"{scene.stem}{round_}" / name for name in ("old", "new")]
    running = [side(room, folder, backend, rust, scene) for folder, (backend, rust) in zip(folders, sides)]
    records = []
    try:
        for process, folder in zip(running, folders):
            process.wait(SIDE_S)
            if not (folder / "record.json").is_file():
                raise RuntimeError(f"no record of {folder.name}: {(folder / 'side.log').read_text(errors='replace')[-2000:]}")
            records.append(json.loads((folder / "record.json").read_text()))
    finally:
        for process in running:
            if process.poll() is None:
                process.kill()
                process.wait()
    return records


def verdict(room: Path, scene: Path, round_: str, new: tuple[Path, str], labels) -> tuple[str, list[str]]:
    """How the two compare on ``scene``: "same", "differs", "not there yet" or "broken", and why."""
    import compare

    for again in ("", "-again"):
        old, made = play(room, scene, round_ + again, new)
        if made["not_yet"]:
            return "not there yet", [made["not_yet"]]
        if old["stopped"]:
            return "broken", [f"today's Python did not get through: {old['stopped']}", old["tail"][-1500:]]
        said = compare.differences(old, made, labels)
        if made["stopped"]:
            said.insert(0, f"{labels[1]} did not get through: {made['stopped']}")
        if said:
            return "differs", said
        if not (slow := compare.late(old, made, labels)):
            break
        # a difference in time alone may come from a loaded machine: once more
    return ("differs", slow) if slow else ("same", [])


def show(name: str, how: str, why: list[str], took: float) -> None:
    head = f"not there yet: {why[0]}" if how == "not there yet" else how
    print(f"{name:28} {head}  ({took:.0f} s)", flush=True)
    if how in ("differs", "broken"):
        for line in why[:8]:
            print("    " + line[:1500])


def compare_all(room: Path, options: argparse.Namespace) -> int:
    rust = rust_of(options)
    new = (BACKEND, ",".join(rust) or "-")
    labels = ("python", "rust") if rust else ("python", "python again")
    counts: dict[str, int] = dict.fromkeys(("same", "differs", "not there yet", "broken"), 0)
    for turn in range(options.times):
        for scene in scenes(options.scenes):
            if rust == ["stage"] and not json.loads(scene.read_text()).get("stage"):
                continue  # nothing of the new stage would be judged
            began = time.monotonic()
            how, why = verdict(room, scene, f"-{turn + 1}", new, labels)
            counts[how] += 1
            show(scene.stem, how, why, time.monotonic() - began)
    print(", ".join(f"{count} {how}" for how, count in counts.items() if count))
    if not sum(counts.values()):
        sys.exit("no scene exercises the selected server")
    red = counts["differs"] or counts["broken"]
    print("verdict:", "RED" if red else "NOT YET" if counts["not there yet"] else "GREEN")
    return 1 if red else 3 if counts["not there yet"] else 0


def mutant(room: Path, fault: dict) -> Path:
    """A copy of today's Python with one fault planted in it; the native code, and what the backend loads from beside it, stay the tree's."""
    top = room / "mutants" / fault["name"].replace(" ", "-")
    copy = top / "backend"
    # The loader hashes files relative to its own resolved location, including workspace inputs outside backend.
    loader = "velody_native.py"
    shutil.copytree(BACKEND, copy, ignore=shutil.ignore_patterns("native", ".native", "queue", "__pycache__", "tests", loader))
    for kept in ("native", ".native", loader):
        (copy / kept).symlink_to(BACKEND / kept)
    for beside in ("guards", "tools"):
        (top / beside).symlink_to(TREE / beside)
    for one in fault.get("changes", [fault]):
        at = copy / one["file"]
        if not at.resolve().is_relative_to(copy):
            sys.exit(f"{fault['name']}: not a private copy: {one['file']}")
        sound = at.read_text()
        if sound.count(one["old"]) != 1:
            sys.exit(f"{fault['name']}: the text to change is not there exactly once in {one['file']}")
        at.write_text(sound.replace(one["old"], one["new"]))
    return copy


def cheats(room: Path, options: argparse.Namespace) -> int:
    faults = json.loads((HERE / "cheats.json").read_text())
    wanted = scenes(options.scenes)
    # A copy with nothing planted must be the same as the tree: else a fault would be noticed for the copy's sake.
    how, why = verdict(room, scenes([faults[0]["scene"]])[0], "-copy", (mutant(room, {"name": "nothing planted", "changes": []}), "-"), ("python", "copy"))
    if how != "same":
        print(f"BROKEN the unchanged copy is not the same as the tree: {how}: {why[:3]}")
        return 1
    missed = planted = 0
    for fault in faults:
        scene = scenes([fault["scene"]])[0]
        if scene not in wanted:
            continue
        planted += 1
        began = time.monotonic()
        how, why = verdict(room, scene, f"-{planted}", (mutant(room, fault), "-"), ("python", "faulty"))
        red = how == "differs"
        missed += not red
        print(f"{'red   ' if red else 'MISSED'} {fault['name']} ({scene.stem}, {time.monotonic() - began:.0f} s): {(why[0] if why else how)[:600]}", flush=True)
    print(f"cheats: {planted} planted, {missed} missed")
    print("verdict:", "GREEN" if planted and not missed else "RED")
    return 0 if planted and not missed else 1


def main() -> int:
    words = sys.argv[1:]
    if words[:1] == ["--sealed"]:
        room, options = Path(words[1]), arguments(words[2:])
        sys.path.insert(0, str(HERE))
        from outside import authority, certificate
        from judge import OUTSIDE

        authority(room / "ca")
        # Both sides and their parallel requests share a CA. Create each key and certificate before starting either side.
        hosts = {OUTSIDE, "calendar.google.com"}
        for scene in scenes(options.scenes):
            for rule in json.loads(scene.read_text()).get("outside", []):
                if rule["service"].startswith("web:"):
                    hosts.add(rule["service"].split(":")[1])
        for host in sorted(hosts):
            certificate(room / "ca", host)
        return cheats(room, options) if options.cheats else compare_all(room, options)
    return outside_the_seal(arguments(words), words)


if __name__ == "__main__":
    sys.exit(main())
