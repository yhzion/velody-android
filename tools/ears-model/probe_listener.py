"""Compare the CPU listener with the original stage on synthetic local WAVs in the offline namespace."""

from __future__ import annotations

import argparse
import ast
import asyncio
import hashlib
import importlib
import itertools
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import wave
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
from unittest.mock import patch

import numpy as np
import torch
from beat_this.inference import Audio2Beats
from torchaudio.pipelines import HDEMUCS_HIGH_MUSDB_PLUS, MMS_FA

STAGE = Path(__file__).resolve().parents[2] / "backend/stage"


def original(args):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    sys.path.insert(0, str(STAGE))
    align = importlib.import_module("align")
    assert align.__file__ and Path(align.__file__).resolve() == STAGE / "align.py"
    export = importlib.import_module("export")
    reference = importlib.import_module("reference")
    ear = align.Ear.__new__(align.Ear)
    ear.unmix = HDEMUCS_HIGH_MUSDB_PLUS._model_factory_func().eval()
    ear.unmix.load_state_dict(torch.jit.load(str(args.demucs), map_location="cpu").state_dict())
    ear.phones = export.phones(args.mms)
    ear.letter = MMS_FA.get_dict()
    ear.pulse = align.Pulse.__new__(align.Pulse)
    ear.pulse.listen = Audio2Beats(checkpoint_path=str(args.beats), device="cpu", float16=False)
    # Only remove the CUDA autocast context from the letter model, as in the independent CPU model probe.
    ear.letters = type(reference.reference()).letters.__get__(ear)
    return align, ear


def consumer():
    # Use the real process reader, request ids and queues without importing stage configuration or services.
    source = STAGE / "songs.py"
    tree = ast.parse(source.read_text())
    tree.body = [n for n in tree.body if isinstance(n, ast.ClassDef) and n.name in ("Resident", "Ear")]
    names = dict(globals(), EAR=Path.home(), itertools=itertools)
    exec(compile(tree, str(source), "exec"), names)
    return names["Ear"]()


# Three separation windows, two letter windows, a beat every half second and two rests in the singing.
LONG = 26 * 44100 + 13


def create(path, seed, frames):
    rng = np.random.default_rng(seed)
    pcm = rng.integers(-6000, 6000, (frames, 2), dtype=np.int16)
    pcm[:3000] = 0
    pcm[frames // 2 : frames // 2 + 3000] = 0
    if frames == LONG:
        pcm = (pcm * np.exp(-(np.arange(frames) % 22050) / 4000)[:, None]).astype(np.int16)
        for rest in (8, 17):
            pcm[rest * 44100 : (rest + 1) * 44100] = 0
    with wave.open(str(path), "wb") as stream:
        stream.setnchannels(2)
        stream.setsampwidth(2)
        stream.setframerate(44100)
        stream.writeframes(pcm.astype("<i2").tobytes())


class Server(HTTPServer):
    inputs: list[str]


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        assert isinstance(self.server, Server)
        assert self.path == "/transcribe"
        body = self.rfile.read(int(self.headers["Content-Length"]))
        assert json.loads(body)["audio_wav_b64"]
        self.server.inputs.append(hashlib.sha256(body).hexdigest())
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"text":"sample"}')

    def log_message(self, *args):
        pass


async def run(args, folder, server):
    port = server.server_port
    assert not 8100 <= port <= 8200 and port != 10100
    align, original_ear = original(args)
    vars(align)["STT"] = f"http://127.0.0.1:{port}/transcribe"
    client = consumer()
    client.command = (str(args.exe), str(args.native), str(port))
    client.env = {"CUDA_VISIBLE_DEVICES": ""}
    await client.wake()
    try:
        assert Path(f"/proc/{client.process.pid}/exe").resolve() == args.exe
        bad = str(folder / "absent.wav")
        try:
            list(original_ear.hear({"audio": bad}))
        except subprocess.CalledProcessError as error:
            expected_error = str(error)[:300]
        else:
            raise AssertionError("missing input accepted by reference")
        try:
            async for _part in client.hear(bad, None):
                raise AssertionError("missing input returned a part")
        except RuntimeError as error:
            assert str(error) == expected_error, str(error)
        else:
            raise AssertionError("missing input accepted")
        pid = client.process.pid
        maps = Path(f"/proc/{pid}/maps").read_text()
        assert "libpython" not in maps and "libtorch_cpu.so" in maps
        assert all(str((args.native / f"libvelody_{name}.so").resolve()) in maps for name in ("align", "beats"))
        counts, rhythm = [], []
        timed = [{"text": text, "t": t} for text, t in (("가 나", 1.0), ("hello world", 4.0), ("사랑해", 9.5), ("one more time", 13.0), ("안녕", 19.0), ("goodbye", 23.0))]
        for i, (seed, length, options) in enumerate(
            [
                # The first line is a note: it is left out, and the others keep their own numbers.
                (1234, 55261, {"lines": [{"text": "[Verse]"}, {"text": "가 나"}, {"text": "test"}], "settle": True, "agreed": True}),
                (55713, 66157, {"lines": None, "transcribe": True}),
                (90441, 44101, {"lines": None, "partial": True}),
                (70437, LONG, {"lines": timed, "settle": True}),
                (31337, LONG, {"lines": None, "transcribe": True}),
            ]
        ):
            path = folder / f"synthetic-{i}.wav"
            create(path, seed, length)
            request = {"audio": str(path), **options}
            server.inputs.clear()
            # decode still invokes the original ffmpeg command; only its final device transfer is omitted.
            with torch.inference_mode(), patch.object(torch.Tensor, "cuda", lambda tensor: tensor):
                expected = list(original_ear.hear(request))
            posts = list(server.inputs)
            server.inputs.clear()
            outputs = [part async for part in client.hear(**request)]
            assert [row.pop("id") for row in outputs] == [i + 1, i + 1] and client.process.pid == pid
            first, second = [part.pop("took") for part in outputs]
            assert 0 <= first <= second and len(expected) == 2 and "beats" in outputs[0] and "lines" in outputs[1]
            if expected != outputs:
                differences = [(j, k) for j, (a, b) in enumerate(zip(expected, outputs, strict=True)) for k in set(a) | set(b) if a.get(k) != b.get(k)]
                if expected[0] != outputs[0]:
                    print("measurement difference", [k for k in expected[0]["beats"] if expected[0]["beats"][k] != outputs[0]["beats"].get(k)])
                raise AssertionError((i, differences))
            assert posts == server.inputs
            counts.append((len(outputs[1]["lines"]), len(posts)))
            rhythm.append(len(outputs[0]["beats"]["beats"]))
            print(f"exact case={i} replies=2 lines={counts[-1][0]} transcription_windows={counts[-1][1]} beats={rhythm[-1]} took={second}", flush=True)
        assert counts[0][0] and counts[1][1] and counts[2] == (0, 0)
        assert counts[3][0] and counts[4][1] > 1 and all(rhythm[3:]), (counts, rhythm)
    finally:
        client.process.stdin.close()
        await asyncio.wait_for(client.listening, timeout=15)
        assert await asyncio.wait_for(client.process.wait(), timeout=5) == 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("native", "exe", "demucs", "mms", "beats"):
        parser.add_argument(key, type=lambda s: Path(s).resolve(strict=True))
    args = parser.parse_args()
    if [name for _, name in socket.if_nameindex()] != ["lo"] or sys.flags.optimize or os.environ.get("CUDA_VISIBLE_DEVICES") != "":
        raise RuntimeError("requires offline CPU namespace with assertions enabled")
    with tempfile.TemporaryDirectory() as directory, Server(("127.0.0.1", 0), Receiver) as server:
        server.inputs = []
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            asyncio.run(run(args, Path(directory), server))
        finally:
            server.shutdown()
            thread.join()
    assert not torch.cuda.is_initialized()
    print("exact missing-input error, same listener recovered, every paired request equal, EOF clean")


if __name__ == "__main__":
    main()
