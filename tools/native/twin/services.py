"""The outside of a twin's world: the model proxy, the recogniser and the synthesiser, answering by what is asked.

A scene's ``outside`` is a list of rules; a request takes the first one that fits and may still be used, else the usual answer of its
service. What no rule and no usual answer covers is answered 599 and fails the scene (``world/outside.py``).

    {"service": "mind", "has": "His words now: 부산", "objects": [{"template": "chat"}, {"say": "네."}],
     "times": 1,          how often; without it as often as asked
     "model": "local/dmvm-flash",   only a request for this model
     "hold": "first",     nothing is said before the step {"release": "first"} (a stream is taken at once)
     "status": 429,       an error of that status instead
     "end": "cut",        the stream ends in the middle
     "piece": 24,         the mind's answer comes so many characters at a time (else at once)
     "how": "silent"|"late"|"reset"|..., "after": 1.0     as in world/outside.py
     "text": "..."}       what the recogniser hears, the ear or another model says; "objects" are the mind's two objects

Services: mind, ear, polish, probe, stage (the stage's streams; usually one short cue), foresight, chat (any other model call), catalog, stt,
tts, senses, and ``web:HOST``.
"""

import base64
import hashlib
import io
import json
import threading
import wave
from urllib.parse import urlsplit

import numpy as np
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, f32_to_pcm16, pcm16_to_f32
from outside import Outside

PORTS = [80, 443, 10100, 8130, 8131, 18765]
MODELS = ["datamaker/bunker-flash", "anthropic/claude-opus-5-6", "anthropic/claude-sonnet-5-6", "local/dmvm-flash", "zai/glm-5.4"]
VOICED = 0.012  # the gateway's own mark (``voice_gateway.VOICE_RMS``)
TONE_HZ, TONE_STEP = 600.0, 200.0  # one tone per utterance of a scene: the recogniser hears which


def tone(utterance: int, frames: int) -> list[bytes]:
    """What the phone sends for the ``utterance``-th utterance of a scene, frame by frame."""
    t = np.arange(frames * FRAME_SAMPLES) / SAMPLE_RATE
    sound = f32_to_pcm16((0.2 * np.sin(2 * np.pi * (TONE_HZ + TONE_STEP * utterance) * t)).astype(np.float32))
    size = FRAME_SAMPLES * 2
    return [sound[i * size : (i + 1) * size] for i in range(frames)]


def heard(wav_b64: str, words: list[str]) -> str:
    """What was said in a recording: the utterances whose tones sound in it, in their order, each once per run."""
    with wave.open(io.BytesIO(base64.b64decode(wav_b64)), "rb") as w:
        sound = pcm16_to_f32(w.readframes(w.getnframes()))
    found: list[int] = []
    for start in range(0, len(sound), FRAME_SAMPLES):
        frame = sound[start : start + FRAME_SAMPLES]
        if len(frame) < FRAME_SAMPLES or float(np.sqrt(np.mean(np.square(frame, dtype=np.float64)))) <= VOICED:
            continue
        hz = int(np.argmax(np.abs(np.fft.rfft(frame)))) * SAMPLE_RATE / FRAME_SAMPLES
        which = round((hz - TONE_HZ) / TONE_STEP)
        if 0 <= which < len(words) and (not found or found[-1] != which):
            found.append(which)
    return " ".join(filter(None, (words[i] for i in found)))


def _json(text: str):
    try:
        return json.loads(text)
    except ValueError:
        return None


def asked(host: str, method: str, target: str, body) -> tuple[str, str]:
    """Which service a request is for, and the words a rule may look into."""
    path = urlsplit(target).path
    said = _json(body) if isinstance(body, str) else None  # a body that is no text is written down as base64
    if host == "127.0.0.1:10100" and path == "/v1/models":
        return "catalog", ""
    if host == "127.0.0.1:10100" and path == "/v1/chat/completions" and isinstance(said, dict):
        messages = said.get("messages") or []
        system = next((str(m.get("content")) for m in messages if m.get("role") == "system"), "")
        last = next((str(m.get("content")) for m in reversed(messages) if m.get("role") == "user"), "")
        if system.startswith("You know one person well and foresee"):
            return "foresight", last
        if said.get("stream"):  # the mind's answer to him, or what the stage has drawn or written
            return "mind" if system.startswith("You are 벨로디") else "stage", last
        if system.startswith("너는 음성 비서 벨로디의 귀"):
            return "ear", last
        if "음성 인식이 받아 적은 보스의 말: " in last:
            return "polish", last
        if last == "안녕" and said.get("max_tokens") == 16:
            return "probe", str(said.get("model", ""))
        return "chat", f"{system}\n{last}"
    if host == "127.0.0.1:8130" and isinstance(said, dict):
        return "stt", ""
    if host == "127.0.0.1:18765":
        return "tts", str((said or {}).get("text", "")) if method == "POST" else ""
    if host == "127.0.0.1:8131":
        return "senses", ""
    return f"web:{host}", target


class Twin(Outside):
    def __init__(self, certificates, address: str, words: list[str], rules: list[dict]):
        super().__init__(certificates, PORTS, address)
        self.words = words
        self.rules = [dict(rule, left=rule.get("times")) for rule in rules]
        self.holds: dict[str, threading.Event] = {}
        self.spoken: dict[str, bytes] = {}  # the made-up recordings
        self.clips: dict[bytes, tuple[str, int, int]] = {}  # a frame as the phone gets it -> the text, which frame of how many

    def release(self, name: str) -> None:
        self.holds.setdefault(name, threading.Event()).set()

    def count(self, service: str) -> int:
        with self.lock:
            return sum(asked(r["host"], r["method"], r["path"], r["body"])[0] == service for r in self.records)

    # ---- answering

    def _synth(self, text: str) -> str:
        """A recording of ``text``: about as long as it takes to say, and every frame of it unlike any other."""
        key = hashlib.sha256(text.encode()).hexdigest()[:16]
        if key in self.spoken:
            return key
        frames = max(3, min(60, len(text) // 2))
        t = np.arange(FRAME_SAMPLES) / SAMPLE_RATE
        wave_of = np.sin(2 * np.pi * (300 + int(key[:4], 16) % 400) * t)
        made = [((4000 + 40 * i) * wave_of).astype("<i2").tobytes() for i in range(frames)]
        for i, frame in enumerate(made):
            self.clips[f32_to_pcm16(pcm16_to_f32(frame))] = (text, i, frames)
        out = io.BytesIO()
        with wave.open(out, "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(SAMPLE_RATE)
            w.writeframes(b"".join(made))
        self.spoken[key] = out.getvalue()
        return key

    def _take(self, host, method, target, body):
        try:
            text = body.decode("utf-8")
        except UnicodeDecodeError:
            if host != "127.0.0.1:8131":
                return None
            text = ""  # /sound takes raw PCM; Outside keeps its full body in the record
        service, words = asked(host, method, target, text)
        if service == "stt":
            words = heard(json.loads(text).get("audio_wav_b64", ""), self.words)
        data = _json(text)
        model = data.get("model", "") if isinstance(data, dict) else ""
        for rule in self.rules:
            if rule["left"] == 0 or rule["service"] != service or str(rule.get("has", "")) not in words or rule.get("model", model) != model:
                continue
            if rule["left"] is not None:
                rule["left"] -= 1
            return self._made(service, words, rule, method, target)
        return self._made(service, words, {}, method, target)

    def _made(self, service: str, words: str, rule: dict, method: str, target: str) -> dict | None:
        """The answer of ``rule``, or the usual one of the service, in the form ``Outside`` sends."""
        entry = {key: rule[key] for key in ("hold", "how", "after", "status", "end", "headers") if key in rule}
        entry["left"] = None
        if rule.get("status", 200) >= 400:
            return entry | {"json": {"error": {"message": "made up"}}}
        if service in ("mind", "stage") or service == "foresight" and rule.get("stream"):
            if service == "stage":
                rule = {"text": '<cue id="lead" place=".1 .2 .8 .3">made up</cue>'} | rule
            elif "objects" not in rule and "text" not in rule:
                return None
            content = rule.get("text") or "".join(json.dumps(one, ensure_ascii=False, separators=(",", ":")) for one in rule["objects"])
            # At once, unless the rule wants it slowly: what has arrived when the voice looks decides what is said in one go.
            size = rule.get("piece", len(content))
            if rule.get("end") == "cut":
                content = content[: len(content) // 2]
            pieces = [content[i : i + size] for i in range(0, len(content), size)]
            events = [{"data": {"choices": [{"delta": {"content": piece}, "finish_reason": None}]}} for piece in pieces]
            if rule.get("end") != "cut":
                events += [{"data": {"choices": [{"delta": {}, "finish_reason": "stop"}]}}, {"data": "[DONE]"}]
            return entry | {"sse": events, "after": rule.get("after", 0.02)}
        if service in ("ear", "polish", "probe", "chat", "foresight"):
            usual = {"ear": "1", "probe": "1", "foresight": "{}"}.get(service)
            if service == "polish":
                usual = words.split("음성 인식이 받아 적은 보스의 말: ", 1)[1].split("\n", 1)[0]
            said = rule.get("text", usual)
            return None if said is None else entry | {"json": {"choices": [{"message": {"role": "assistant", "content": said}, "finish_reason": "stop"}]}}
        if service == "catalog":
            return entry | {"json": {"data": [{"id": one} for one in MODELS]}}
        if service == "stt":
            return entry | {"json": {"text": rule.get("text", words)}}
        if service == "tts" and method == "POST":
            return entry | {"json": {"url": f"/audio/{self._synth(words)}.wav"}}
        if service == "tts" and (key := urlsplit(target).path.removeprefix("/audio/").removesuffix(".wav")) in self.spoken:
            return entry | {"b64": base64.b64encode(self.spoken[key]).decode()}
        if service == "web:calendar.google.com":  # the days off, which the stage asks for on its own
            return entry | {"text": "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"}
        return rule | entry if rule else None

    def _answer(self, connection, entry):
        if not (name := entry.get("hold")):
            return super()._answer(connection, entry)
        released = self.holds.setdefault(name, threading.Event())
        events = entry.pop("sse", None)
        if events is not None:  # the call is taken and nothing is said yet: the stage gives up a model that does not take one
            connection.sendall(b"HTTP/1.1 200 Made Up\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
        while not released.is_set():
            self.wait(connection, 0.05)  # leaves as soon as the client has gone
        if events is None:
            return super()._answer(connection, entry)
        for event in events:
            data = event["data"] if isinstance(event["data"], str) else json.dumps(event["data"], ensure_ascii=False)
            piece = f"data: {data}\n\n".encode()
            connection.sendall(b"%x\r\n%s\r\n" % (len(piece), piece))
        connection.sendall(b"0\r\n\r\n")
        return None
