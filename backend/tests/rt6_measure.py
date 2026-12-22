#!/usr/bin/env python3
"""RT6 measurement: transcription time of real Korean utterances, idle and while images are generated.

    rt6_measure.py prepare /tmp/rt6/fleurs            FLEURS ko_kr dev -> /tmp/rt6/utt/*.wav (16 kHz, int16)
    rt6_measure.py run LABEL STT_URL COMFY_URL LOAD   LOAD = idle | busy; appends /tmp/rt6/RESULT.jsonl

Busy keeps the ComfyUI queue at COMFY_QLEN flux images (default 6). Each line of the result has the
client time, the server's own wait and infer times when the service reports them, and whether an image
was being generated when the request started and ended.
"""

import base64
import json
import os
import random
import re
import subprocess
import threading
import sys
import time
import urllib.request
import wave
from pathlib import Path

import numpy as np
from scipy.io import wavfile

ROOT = Path("/tmp/rt6")
UTT = ROOT / "utt"
OUT = ROOT / "RESULT.jsonl"
QLEN = int(os.environ.get("COMFY_QLEN", "6"))


def prepare(src: Path, count: int = 60) -> None:
    rows = [line.split("\t") for line in (src / "dev.tsv").read_text(encoding="utf-8").splitlines()[1:]]
    UTT.mkdir(parents=True, exist_ok=True)
    picked = []
    for row in rows:
        path = src / "dev" / (row[1] if row[1].endswith(".wav") else row[1] + ".wav")
        rate, data = wavfile.read(path)
        if data.ndim > 1:
            data = data.mean(axis=1)
        data = data.astype(np.float32) / 32768.0 if data.dtype == np.int16 else data.astype(np.float32)
        secs = len(data) / rate
        if not 1.0 <= secs <= 10.0:
            continue
        from scipy.signal import resample_poly

        g = np.gcd(rate, 16000)
        pcm = (np.clip(resample_poly(data, 16000 // g, rate // g), -1, 1) * 32767).astype("<i2")
        picked.append((secs, row[2], pcm))
    picked.sort()
    step = len(picked) / count
    chosen = [picked[min(int(i * step), len(picked) - 1)] for i in range(count)]
    for f in UTT.glob("*.wav"):
        f.unlink()
    for i, (secs, text, pcm) in enumerate(chosen):
        with wave.open(str(UTT / f"{i:02d}.wav"), "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(16000)
            w.writeframes(pcm.tobytes())
        (UTT / f"{i:02d}.txt").write_text(f"{secs:.2f}\t{text}\n", encoding="utf-8")
    print(f"{len(chosen)} utterances, {min(p[0] for p in chosen):.1f}-{max(p[0] for p in chosen):.1f} s")


def comfy_call(url: str, path: str, body: dict | None = None) -> dict:
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url + path, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        raw = resp.read()
        return json.loads(raw) if raw else {}


def busy_running(comfy: str | None) -> bool:
    if not comfy:
        return False
    return bool(comfy_call(comfy, "/api/queue").get("queue_running"))


def busy_fill(comfy: str, prompt: dict, ids: list[str]) -> None:
    while len(ids) < QLEN:
        prompt["noise"]["inputs"]["noise_seed"] = random.randrange(1 << 40)
        ids.append(comfy_call(comfy, "/api/prompt", {"prompt": prompt, "client_id": "rt6"})["prompt_id"])


def busy_wait(comfy: str) -> None:
    while comfy_call(comfy, "/api/queue").get("queue_running"):
        time.sleep(0.5)


def pct(values: list[float], q: float) -> float:
    values = sorted(values)
    return values[min(int(q * len(values)), len(values) - 1)]


class GpuSampler:
    """Per-process SM use of GPU 0 from nvidia-smi pmon, one line per second."""

    def __init__(self, mine: set[int]):
        self.mine = mine
        self.last: dict[int, int] = {}
        self.proc = subprocess.Popen(
            ["nvidia-smi", "pmon", "-i", "0", "-s", "u", "-d", "1"], stdout=subprocess.PIPE, text=True)
        self.thread = threading.Thread(target=self._read, daemon=True)
        self.thread.start()

    def _read(self) -> None:
        for line in self.proc.stdout:
            m = re.match(r"\s*0\s+(\d+)\s+\S+\s+(\d+|-)", line)
            if m and m.group(2) != "-":
                self.last[int(m.group(1))] = int(m.group(2))

    def others(self) -> dict[str, int]:
        out: dict[str, int] = {}
        for pid, sm in self.last.items():
            if pid not in self.mine:
                try:
                    name = Path(f"/proc/{pid}/comm").read_text().strip()
                except OSError:
                    continue
                out[name] = max(out.get(name, 0), sm)
        return out


def run(label: str, stt: str, comfy: str | None, load: str) -> None:
    mine = set()
    for pattern in ("voice_service", "main.py --listen 127.0.0.1 --port 8189"):
        mine.update(int(p) for p in subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split())
    mine.add(os.getpid())
    health = json.load(urllib.request.urlopen(stt.replace("/transcribe", "/health"), timeout=10))
    if health.get("whisper_runtime") != os.environ.get("EXPECT_RUNTIME", "cuda:float16"):
        sys.exit(f"not measuring: the transcriber runs on {health.get('whisper_runtime')}")
    sampler = GpuSampler(mine)
    time.sleep(1.5)
    prompt = json.load((ROOT / "flux_min.json").open())["prompt"]
    if load == "busy":
        comfy_call(comfy, "/api/queue", {"clear": True})
        busy_fill(comfy, prompt, [])
        busy_wait(comfy)  # the first image loads the model: not a measurement
    elif comfy:
        comfy_call(comfy, "/api/queue", {"clear": True})
    wavs = sorted(UTT.glob("*.wav"))
    for w in wavs:
        raw = w.read_bytes()
        body = json.dumps({"audio_wav_b64": base64.b64encode(raw).decode()}).encode()
        if load == "busy":
            ids = comfy_call(comfy, "/api/queue")["queue_pending"]  # the queue stays at QLEN images, no more
            busy_fill(comfy, prompt, [item[1] for item in ids])
        start_running = busy_running(comfy)
        gpu = {}
        time.sleep(1.0)  # one pmon sample before the request is counted
        t0 = time.perf_counter()
        req = urllib.request.Request(stt, data=body, headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=60) as resp:
            res = json.loads(resp.read())
        wall = time.perf_counter() - t0
        for name, sm in sampler.others().items():  # what ran during the request, as pmon saw it
            gpu[name] = max(gpu.get(name, 0), sm)
        end_running = busy_running(comfy)
        ref = (UTT / (w.stem + ".txt")).read_text(encoding="utf-8").split("\t")[1].strip()
        rec = {
            "label": label,
            "utt": w.stem,
            "wall_ms": round(wall * 1000, 1),
            "client_ms": res.get("latency_ms"),
            "wait_ms": res.get("wait_ms"),
            "infer_ms": res.get("infer_ms"),
            "passes": res.get("passes"),
            "fallback": res.get("fallback_language"),
            "duration_s": res.get("duration_s"),
            "gpu_other": gpu,
            "at": round(t0, 2),
            "gen_start": start_running,
            "gen_end": end_running,
            "text_ok": res.get("text", "").replace(" ", "") == ref.replace(" ", ""),
        }
        with OUT.open("a") as f:
            f.write(json.dumps(rec, ensure_ascii=False) + "\n")
        print(json.dumps(rec, ensure_ascii=False), flush=True)
        time.sleep(0.4)


def report() -> None:
    recs = [json.loads(line) for line in OUT.read_text().splitlines() if line.strip()]
    labels = list(dict.fromkeys(r["label"] for r in recs))
    print(f"{'label':14} {'n':>3} {'p50':>7} {'p90':>7} {'max':>7} | {'wait50':>6} {'wait90':>6} | {'infer50':>7} {'infer90':>7} | {'fb':>3} {'pass2':>5} {'exact':>5}")
    for label in labels:
        rs = [r for r in recs if r["label"] == label]
        wall = [r["wall_ms"] for r in rs]
        waits = [r["wait_ms"] for r in rs if r.get("wait_ms") is not None]
        infers = [r["infer_ms"] for r in rs if r.get("infer_ms") is not None]

        def two(v):
            return f"{pct(v, 0.5):6.0f} {pct(v, 0.9):6.0f}" if v else "     -      -"

        print(
            f"{label:14} {len(rs):3d} {pct(wall, 0.5):7.0f} {pct(wall, 0.9):7.0f} {max(wall):7.0f} | {two(waits)} | "
            f" {two(infers).replace("  ", " ")} | {sum(bool(r['fallback']) for r in rs):3d} "
            f"{sum((r.get('passes') or 1) > 1 for r in rs):5d} {sum(r['text_ok'] for r in rs):5d}"
        )


if __name__ == "__main__":
    if sys.argv[1] == "prepare":
        prepare(Path(sys.argv[2]))
    elif sys.argv[1] == "run":
        run(*sys.argv[2:6])
    else:
        report()
