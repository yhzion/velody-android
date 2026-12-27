"""Client for the Haru vLLM-Omni realtime duplex endpoint.

Mirrors ``haru.backends.VllmConversation``: ``session.update`` carries the
character card and the voice reference, every appended 3200-sample frame of
user audio (float32, 24 kHz) is answered by one model frame of PCM16 audio and
optional transcript text. The model is input-driven: without appended frames
it does not advance.
"""

from __future__ import annotations

import asyncio
import base64
import io
import json
import wave
from dataclasses import dataclass, field

import numpy as np
import websockets

SAMPLE_RATE = 24_000
FRAME_SAMPLES = 3200
FRAME_SECONDS = FRAME_SAMPLES / SAMPLE_RATE
FRAME_BYTES_PCM16 = FRAME_SAMPLES * 2
SYSTEM_PROMPT_MAX_CHARS = 4000

CARD_FIELDS = ("persona", "name", "gender", "backchannel", "other_name", "relationship", "situation")
KO_TEMPLATE = {
    "lead": "당신은 아래에 설명된 인물이며, 상대방과 음성으로 대화합니다.",
    "headers": {
        "persona": "[당신의 인물 설정]",
        "name": "[당신의 이름]",
        "gender": "[당신의 성별]",
        "backchannel": "[당신의 맞장구]",
        "other_name": "[상대방의 이름]",
        "relationship": "[관계]",
        "situation": "[상황]",
    },
    "gender": {"female": "여성", "male": "남성"},
    "backchannel": {"low": "적음", "mid": "보통", "high": "많음"},
}


def render_card(card: dict, template: dict | None = None) -> str:
    """Character card text in Haru's own layout (``haru.prompt.render_card``)."""
    template = template or KO_TEMPLATE
    lines = [template["lead"]]
    for key in CARD_FIELDS:
        value = str(card.get(key) or "").strip()
        if key in ("gender", "backchannel"):
            value = template[key].get(value, "")
        if value:
            lines += [template["headers"][key], value]
    return "\n".join(lines)


def pcm16_to_f32(data: bytes) -> np.ndarray:
    return np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768.0


def f32_to_pcm16(audio: np.ndarray) -> bytes:
    return (np.clip(audio, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()


def wav_data_uri(audio: np.ndarray) -> str:
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(f32_to_pcm16(np.asarray(audio, dtype=np.float32)))
    return "data:audio/wav;base64," + base64.b64encode(buffer.getvalue()).decode("ascii")


def wav_bytes_to_f32(data: bytes) -> np.ndarray:
    with wave.open(io.BytesIO(data), "rb") as w:
        if w.getframerate() != SAMPLE_RATE or w.getsampwidth() != 2:
            raise ValueError("reference voice must be 16-bit 24 kHz WAV")
        pcm = pcm16_to_f32(w.readframes(w.getnframes()))
        if w.getnchannels() > 1:
            pcm = pcm.reshape(-1, w.getnchannels()).mean(axis=1)
        return pcm


class FrameAssembler:
    """Collects float32 audio and hands it out in whole model frames."""

    def __init__(self, frame_samples: int = FRAME_SAMPLES):
        self.frame_samples = frame_samples
        self._pending = np.zeros(0, dtype=np.float32)

    @property
    def pending(self) -> int:
        return int(self._pending.shape[0])

    def push(self, pcm: np.ndarray) -> list[np.ndarray]:
        self._pending = np.concatenate([self._pending, np.asarray(pcm, dtype=np.float32).reshape(-1)])
        count = self._pending.shape[0] // self.frame_samples
        frames = [self._pending[i * self.frame_samples : (i + 1) * self.frame_samples].copy() for i in range(count)]
        self._pending = self._pending[count * self.frame_samples :]
        return frames


@dataclass
class Frame:
    audio: np.ndarray
    text: str
    index: int


HARU_OPEN_TIMEOUT_S = 120.0  # a busy server may queue a new session behind running ones


class HaruError(RuntimeError):
    def __init__(self, message: str, code: str = "haru_error"):
        super().__init__(message)
        self.code = code


@dataclass
class HaruSession:
    url: str
    temperature: float = 0.7
    guidance_scale: float = 1.5
    top_k: int = 25
    top_p: float = 1.0
    _socket: object = None
    _reader: asyncio.Task | None = None
    _audio: asyncio.Queue = field(default_factory=asyncio.Queue)
    _text: str = ""
    index: int = 0
    closed: bool = False

    async def open(self, instructions: str, reference_wav: bytes, speak_first: bool = False) -> Frame:
        if len(instructions) > SYSTEM_PROMPT_MAX_CHARS:
            raise HaruError("card is longer than 4000 characters", "prompt_too_long")
        reference = wav_bytes_to_f32(reference_wav)
        session = {
            "modalities": ["audio", "text"],
            "instructions": instructions,
            "input_audio_format": "pcm_f32le",
            "output_audio_format": "pcm16",
            "sample_rate_hz": SAMPLE_RATE,
            "audio": {"input": {"sample_rate_hz": SAMPLE_RATE}, "output": {"sample_rate_hz": SAMPLE_RATE}},
            "turn_detection": None,
            "temperature": self.temperature,
            "extra_body": {
                "auto_response": True,
                "guidance_scale": self.guidance_scale,
                "top_k": self.top_k,
                "top_p": self.top_p,
                "speak_first": speak_first,
            },
            "ref_audio": wav_data_uri(reference),
        }
        try:
            self._socket = await websockets.connect(self.url, max_size=None, ping_interval=20, open_timeout=15)
        except OSError as exc:
            raise HaruError(f"cannot reach Haru: {exc}", "haru_down") from exc
        try:
            await self._socket.send(json.dumps({"type": "session.update", "session": session}))
            while True:
                event = json.loads(await asyncio.wait_for(self._socket.recv(), timeout=HARU_OPEN_TIMEOUT_S))
                kind = event.get("type")
                if kind == "session.created":
                    break
                if kind == "error":
                    raise HaruError(_error_message(event), _error_code(event))
        except HaruError:
            await self.close()
            raise
        except (websockets.exceptions.WebSocketException, asyncio.TimeoutError, OSError, ValueError) as exc:
            # A dropped socket or a silent server must not escape as a raw ConnectionClosed: callers
            # catch HaruError, and the phone link uses the same exception class.
            await self.close()
            raise HaruError(f"Haru session did not start: {exc}", "haru_unavailable") from exc
        self._reader = asyncio.create_task(self._read())
        return await self.step(np.zeros(FRAME_SAMPLES, dtype=np.float32))

    async def step(self, user_audio: np.ndarray) -> Frame:
        if self.closed or self._socket is None:
            raise HaruError("session is closed", "closed")
        pcm = np.asarray(user_audio, dtype="<f4").reshape(-1)
        await self._socket.send(
            json.dumps(
                {
                    "type": "input_audio_buffer.append",
                    "audio": base64.b64encode(pcm.tobytes()).decode("ascii"),
                    "format": "pcm_f32le",
                    "sample_rate_hz": SAMPLE_RATE,
                }
            )
        )
        audio = await self._audio.get()
        if isinstance(audio, Exception):
            self.closed = True
            raise audio
        text, self._text = self._text, ""
        frame = Frame(audio=audio, text=text, index=self.index)
        self.index += 1
        return frame

    async def _read(self) -> None:
        try:
            async for message in self._socket:
                if not isinstance(message, str):
                    continue
                event = json.loads(message)
                kind = event.get("type")
                if kind == "response.output_audio.delta":
                    self._audio.put_nowait(pcm16_to_f32(base64.b64decode(event["delta"])))
                elif kind == "response.output_audio_transcript.delta":
                    self._text += event.get("delta", "")
                elif kind == "error":
                    self._audio.put_nowait(HaruError(_error_message(event), _error_code(event)))
            self._audio.put_nowait(HaruError("Haru closed the session", "closed"))
        except Exception as exc:  # surfaced to the caller of step()
            self._audio.put_nowait(exc)

    async def close(self) -> None:
        if self.closed and self._socket is None:
            return
        self.closed = True
        if self._socket is not None:
            try:
                await self._socket.send(json.dumps({"type": "session.close"}))
            except Exception:  # noqa: BLE001  the line is given up anyway
                pass
            try:
                await self._socket.close()
            except Exception:  # noqa: BLE001  the line is given up anyway
                pass
        if self._reader is not None:
            self._reader.cancel()
        self._socket = None


def _error_message(event: dict) -> str:
    error = event.get("error")
    if isinstance(error, dict):
        return str(error.get("message") or error.get("code") or error)
    return str(error or event)


def _error_code(event: dict) -> str:
    error = event.get("error")
    if isinstance(error, dict) and error.get("code"):
        return str(error["code"])
    return "haru_error"
