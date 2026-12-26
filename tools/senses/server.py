"""Velody's senses: what a place sounds like, and what a text means. One small service for both, on this machine alone (http://127.0.0.1:8131).

    POST /sound   16 bit mono PCM of 24 kHz        -> {"speech": 0.9, "singing": 0.0, ...}: the share of the time in which each can be heard
    POST /mean    {"texts": [...], "question": b}  -> {"vectors": "<base64 of float32, one row of 768 for each text>"}
    GET  /health

The models were chosen on 2026-12-25, on real recordings and on his own words (docs/conversation-support.md has the numbers):
- facebook/pe-a-frame-small (Apache 2.0) knows any sound that can be described in words. Only its ear stays in memory; the descriptions are read once, at the start.
- google/embeddinggemma-2 (Apache 2.0) found the right one of 533 exchanges among its first eight for 81 % of the questions, plain comparison of letters for 40 %.

Everything goes on without this service: the words must do then."""

from __future__ import annotations

import base64
import gc
import json
import logging
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import numpy as np
import torch
from transformers import AutoModel, AutoTokenizer, PeAudioFrameLevelModel, PeAudioProcessor

log = logging.getLogger("senses")
PORT = int(os.environ.get("VELODY_SENSES_PORT", "8131"))
DEVICES = os.environ.get("VELODY_SENSES_DEVICE", "cuda:0,cpu").split(",")  # the first that has room; the processor takes 2 s for 10 s of sound, a card 0.04 s
EAR, EAR_AT = "facebook/pe-a-frame-small", "e5fc71c1f0be50279f52f292390b589780079e13"
MEANING, MEANING_AT = "google/embeddinggemma-2", "f9972ac22e696a105c482202646979e33e4b5a1e"
HEARD_RATE, EAR_RATE = 24_000, 48_000
LONGEST_S = 30
SOUNDS = {"speech": "a person speaking", "singing": "people singing", "music": "instrumental music", "hymn": "a church congregation singing a hymn", "sermon": "a preacher giving a sermon",
          "meeting": "people discussing in a meeting", "chat": "friends chatting", "crowd": "crowd noise in a cafe", "car": "the inside of a driving car"}


class Senses:
    def __init__(self, device: str):
        self.device = device
        self.lock = threading.Lock()  # one at a time: either takes some hundredths of a second
        began = time.monotonic()
        model = PeAudioFrameLevelModel.from_pretrained(EAR, revision=EAR_AT, dtype=torch.bfloat16).to(self.device).eval()
        self.hears = PeAudioProcessor.from_pretrained(EAR, revision=EAR_AT)
        self.ear = model
        self.words = None
        with torch.inference_mode():
            out = model(**self._sound(np.zeros(HEARD_RATE, np.float32), list(SOUNDS.values())))
            self.words = out.text_audio_embeds.float()
        del model.text_model, model.text_audio_head  # what the descriptions mean is known now
        self.reads = AutoTokenizer.from_pretrained(MEANING, revision=MEANING_AT, padding_side="right")
        self.meaning = AutoModel.from_pretrained(MEANING, revision=MEANING_AT, dtype=torch.bfloat16).to(self.device).eval()
        gc.collect()
        torch.cuda.empty_cache()
        log.info("ready on %s after %.0f s%s", device, time.monotonic() - began, f" with {torch.cuda.memory_allocated(device) / 1e9:.1f} GB" if device != "cpu" else "")

    def _sound(self, audio: np.ndarray, texts: list[str]) -> dict:
        at = np.arange(len(audio) * EAR_RATE // HEARD_RATE) * (HEARD_RATE / EAR_RATE)
        wide = np.interp(at, np.arange(len(audio)), audio).astype(np.float32)
        inputs = self.hears(audio=[wide], text=texts, return_tensors="pt", padding=True, sampling_rate=EAR_RATE)
        return {k: (v.to(self.device, torch.bfloat16) if v.is_floating_point() else v.to(self.device)) for k, v in inputs.items()}

    def sound(self, pcm: bytes) -> dict[str, float]:
        audio = np.frombuffer(pcm[:LONGEST_S * HEARD_RATE * 2], np.int16).astype(np.float32) / 32768
        if len(audio) < HEARD_RATE // 2:
            raise ValueError("too short")
        inputs = self._sound(audio, ["x"])
        with self.lock, torch.inference_mode():
            shares = (self._scores(inputs) > 0).float().mean(0)
        return {name: round(share, 2) for name, share in zip(SOUNDS, shares.tolist())}

    def _scores(self, inputs: dict) -> torch.Tensor:
        """Frames x sounds; above 0 a sound is more likely there than not."""
        heard = self.ear.audio_encoder(inputs["input_values"], padding_mask=inputs.get("padding_mask"), return_dict=True)
        frames = self.ear.audio_head(heard.last_hidden_state)[0].float()
        return frames @ self.words.T * self.ear.text_audio_logit_scale.float() + self.ear.text_audio_logit_bias.float()

    def mean(self, texts: list[str], question: bool) -> np.ndarray:
        out = []
        for at in range(0, len(texts), 32):
            told = [f"task: search result | query: {t}" if question else f"title: none | text: {t}" for t in texts[at:at + 32]]
            x = self.reads(told, padding=True, truncation=True, max_length=768, return_tensors="pt").to(self.device)
            with self.lock, torch.inference_mode():
                hidden = self.meaning(**x).last_hidden_state.float()
            mask = x["attention_mask"][..., None]
            out.append(torch.nn.functional.normalize((hidden * mask).sum(1) / mask.sum(1), dim=-1).cpu().numpy())
        return np.concatenate(out).astype(np.float32) if out else np.zeros((0, 768), np.float32)


class Door(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    senses: Senses

    def log_message(self, *args) -> None:
        """What is heard and read here is nobody's business."""

    def answer(self, code: int, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self) -> None:
        self.answer(200, {"ok": True, "sounds": list(SOUNDS)}) if self.path == "/health" else self.answer(404, {})

    def do_POST(self) -> None:
        body = self.rfile.read(min(int(self.headers.get("Content-Length") or 0), 16_000_000))
        try:
            if self.path == "/sound":
                return self.answer(200, self.senses.sound(body))
            if self.path == "/mean":
                asked = json.loads(body)
                return self.answer(200, {"vectors": base64.b64encode(self.senses.mean([str(t) for t in asked["texts"]], bool(asked.get("question"))).tobytes()).decode()})
        except (ValueError, KeyError, TypeError) as exc:
            return self.answer(400, {"error": str(exc)[:200]})
        except torch.OutOfMemoryError:
            torch.cuda.empty_cache()
            log.warning("no room on the card for %s", self.path)
            return self.answer(503, {"error": "no room on the card"})
        self.answer(404, {})


def somewhere() -> Senses:
    for device in DEVICES[:-1]:
        try:
            return Senses(device)
        except (torch.OutOfMemoryError, RuntimeError, AssertionError) as exc:
            log.warning("not on %s: %s", device, str(exc)[:160])
            gc.collect()
            torch.cuda.empty_cache()
    return Senses(DEVICES[-1])


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    Door.senses = somewhere()
    ThreadingHTTPServer(("127.0.0.1", PORT), Door).serve_forever()
