"""Offline CPU comparison: probe_beats.py CHECKPOINT NATIVE_DIR BEAT_PROBE [--pairs 5]."""

import argparse
import hashlib
import importlib
import json
import os
from pathlib import Path
import socket
import statistics
import subprocess
import sys
import tempfile
import time

import numpy as np
import soxr
import torch
from beat_this.inference import Audio2Beats


def inputs():
    # Include odd sample counts, reflected boundaries, and the first shifted chunk after a 1488-frame step.
    rng = np.random.default_rng(70437)
    yield np.zeros(1025, dtype=np.float32)
    yield rng.uniform(-0.1, 0.1, 44101).astype(np.float32)
    for n in (44100 * 6, 882 * 1487, 882 * 1488 + 1):
        wave = np.zeros(n, dtype=np.float32)
        for i, start in enumerate(range(100, n, 22050)):
            burst = wave[start : start + 3000]
            decay = np.exp(-np.arange(len(burst)) / 900)
            burst[:] = rng.uniform(-1, 1, len(burst)) * decay * (0.9 if i % 4 == 0 else 0.4)
        yield wave


def rss(pid):
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    return int(next(row.split()[1] for row in status if row.startswith("VmHWM:")))


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def ask(proc, operation, index):
    print(json.dumps({operation: index}), file=proc.stdin, flush=True)
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError(f"native failed on {operation} {index}")
    return json.loads(line)


def refuse(exe, native, folder):
    broken = folder / "broken"
    broken.mkdir()
    (broken / "libvelody_beats.so").symlink_to(native / "libvelody_beats.so")
    (broken / "mel.pt").symlink_to(native / "mel.pt")
    for kind in ("missing", "malformed", "wrong_shape"):
        if kind == "malformed":
            (broken / "beats.pt").write_bytes(b"invalid graph")
        if kind == "wrong_shape":
            torch.jit.trace(torch.nn.Identity(), torch.zeros(1, 100, 128)).save(str(broken / "beats.pt"))
        result = subprocess.run([exe, broken, folder / "0.pcm"], input=b'{"listen":0}\n', capture_output=True, timeout=15, check=False)
        if result.returncode != 1 or (b"Missing(" if kind == "missing" else b"Model(") not in result.stderr:
            raise RuntimeError(f"unexpected response to {kind}: {result.returncode}")
    for length in (0, 1024):
        short = folder / "short.pcm"
        np.zeros(length, dtype="<f4").tofile(short)
        result = subprocess.run([exe, native, short], input=b'{"listen":0}\n', capture_output=True, timeout=15, check=False)
        if result.returncode != 1 or b"InvalidInput(" not in result.stderr:
            raise RuntimeError(f"unexpected response to {length} samples")


@torch.inference_mode()
def compare(checkpoint, native, exe, pairs, folder):
    if digest(checkpoint) != "8c328b45f59d8dd3dff219253ff6a8d6482be57d0133a29140e2febbf8eb8331":
        raise ValueError("wrong local final0 checkpoint")
    stage = Path(__file__).resolve().parents[2] / "backend/stage"
    sys.path.insert(0, str(stage))
    analyze = importlib.import_module("analyze")
    assert analyze.__file__ and Path(analyze.__file__).resolve() == stage / "analyze.py"
    ref = analyze.Pulse.__new__(analyze.Pulse)
    ref.listen = Audio2Beats(checkpoint_path=str(checkpoint), device="cpu", float16=False)
    waves = list(inputs())
    paths = [folder / f"{i}.pcm" for i in range(len(waves))]
    for path, wave in zip(paths, waves, strict=True):
        wave.tofile(path)
    refuse(exe, native, folder)
    print("refused missing, malformed, wrong shape, empty and too-short inputs", flush=True)
    library = native / "libvelody_beats.so"
    print(
        json.dumps(
            {
                "sha256": {f.name: digest(f) for f in (exe, library, native / "mel.pt", native / "beats.pt", checkpoint)},
                "torch": torch.__version__,
                "soxr": soxr.__version__,
                "threads": torch.get_num_threads(),
            }
        ),
        flush=True,
    )
    totals = {key: 0 for key in ("resampled", "mel", "beat", "downbeat")}
    timings = []
    with subprocess.Popen([exe, native, *paths], text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        assert proc.stdin and proc.stdout
        try:
            if proc.stdout.readline().strip() != "ready":
                raise RuntimeError("beat probe failed to load")
            assert Path(f"/proc/{proc.pid}/exe").resolve() == exe
            maps = Path(f"/proc/{proc.pid}/maps").read_text()
            assert str(library) in maps and "libtorch_cpu.so" in maps and "libpython" not in maps
            nonempty = 0
            for i, (path, wave) in enumerate(zip(paths, waves, strict=True)):
                resampled = soxr.resample(wave, analyze.RATE, 22050)
                mel = ref.listen.signal2spect(wave, analyze.RATE)
                beat, downbeat = ref.listen.spect2frames(mel)
                for name, values in (("resampled", resampled), ("mel", mel.numpy()), ("beat", beat.numpy()), ("downbeat", downbeat.numpy())):
                    assert values.dtype == np.float32 and np.isfinite(values).all()
                    values.tofile(path.with_suffix("." + name))
                    totals[name] += int(values.size)
                expected = list(ref(wave))
                for kind in ("compare", "listen"):
                    actual, _ = ask(proc, kind, i)
                    if actual != expected:
                        raise AssertionError(f"event mismatch {kind} {i}")
                nonempty += bool(expected[0] and expected[1])
                print(f"case={i} samples={len(wave)} frames={len(beat)} beats={len(expected[0])} bars={len(expected[1])}", flush=True)
            assert nonempty > 0
            print("bit-identical intermediate values", totals, flush=True)
            for i in (1, 2):
                runs = {"python": [], "rust": []}
                for turn in range(pairs):
                    if turn % 2 == 0:
                        actual, ns = ask(proc, "listen", i)
                    start = time.perf_counter_ns()
                    expected = list(ref(waves[i]))
                    elapsed = time.perf_counter_ns() - start
                    if turn % 2:
                        actual, ns = ask(proc, "listen", i)
                    if actual != expected:
                        raise AssertionError(f"timed event mismatch {i} {turn}")
                    runs["python"].append(elapsed / 1e6)
                    runs["rust"].append(ns / 1e6)
                if pairs:
                    timings.append({"samples": len(waves[i]), "ms": runs, "median_ms": {k: statistics.median(v) for k, v in runs.items()}})
            print(json.dumps({"timing": timings, "peak_kib": {"python_reference_and_judge": rss(os.getpid()), "rust": rss(proc.pid)}}), flush=True)
        finally:
            proc.stdin.close()
        assert proc.wait(timeout=10) == 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--pairs", type=int, default=0)
    args = parser.parse_args()
    if [name for _, name in socket.if_nameindex()] != ["lo"] or sys.byteorder != "little":
        raise RuntimeError("run in the offline Linux test namespace on little-endian CPU")
    if args.pairs < 0 or sys.flags.optimize:
        raise ValueError("expected nonnegative pair count and enabled assertions")
    with tempfile.TemporaryDirectory() as folder:
        compare(args.checkpoint.resolve(strict=True), args.native.resolve(strict=True), args.exe.resolve(strict=True), args.pairs, Path(folder))
    assert not torch.cuda.is_initialized()


if __name__ == "__main__":
    main()
