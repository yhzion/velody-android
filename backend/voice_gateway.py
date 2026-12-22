#!/usr/bin/env python3
"""Velody voice gateway: phone <-> Haru full-duplex bridge with ears and hands.

One WebSocket per phone (see ``protocol.py``). The gateway

- streams the phone microphone into a Haru realtime session and Haru's voice
  back to the phone (Haru is input-driven: one model frame per user frame);
- runs its own voice-activity segmentation on the uplink and transcribes each
  utterance with the workstation STT, which drives the wake phrase, the stop
  phrase, memory and the intent router;
- turns intents into actions (Rex, weather, music, scenes, development) whose
  results reach the phone as cards/scenes and reach the boss's ears through a
  Haru "report" rollover: a fresh session whose card carries the facts and
  speaks first.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import io
import json
import logging
import math
from collections import deque
import os
import secrets
import time
import uuid
import wave
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Awaitable, Callable

import numpy as np
import websockets
from websockets.asyncio.server import ServerConnection, serve
from websockets.exceptions import ConnectionClosed

from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, FrameAssembler, HaruError, HaruSession, f32_to_pcm16, pcm16_to_f32
import phrases
from protocol import FEATURES, GATEWAY_PORT, SERVER_VERSION, TAP_IDLE_SECONDS, msg

log = logging.getLogger("velody.gateway")

HOME = Path.home()
STATE_DIR = HOME / ".local/share/velody"
REF_VOICE = STATE_DIR / "voice/ref.wav"
TOKEN_FILE = Path(os.environ.get("VELODY_GATEWAY_TOKEN_FILE") or HOME / ".config/velody/gateway.token")
HARU_URL = os.environ.get("VELODY_HARU_WS", "ws://127.0.0.1:8110/v1/realtime?duplex=1")
FRAME_SECONDS = FRAME_SAMPLES / SAMPLE_RATE
ROLLOVER_FRAMES = int(os.environ.get("VELODY_ROLLOVER_FRAMES", "24000"))
TAP_NO_SPEECH_SECONDS = 10.0
ASSISTANT_TURN_GAP = 1.2
EARLY_HOLD_S = 5.0  # an early stop that no request follows is lifted after this
MUSIC_GAP_S = 3.0  # between two songs the phone reports a stop; the conversation reopens only after this
MUSIC_START_S = 15.0  # a song sent to the phone that never plays gives the conversation back after this
CALL_WINDOW_S = 15.0  # while music plays, small talk is answered this long after the boss calls Velody by name
MERGE_GAP_S = 0.8  # a pause shorter than this keeps the boss's words in one request
VOICE_RMS = 0.012
DISTILL_EVERY = 6


def load_token() -> str:
    TOKEN_FILE.parent.mkdir(parents=True, exist_ok=True)
    if not TOKEN_FILE.exists():
        TOKEN_FILE.write_text(secrets.token_urlsafe(24))
        TOKEN_FILE.chmod(0o600)
    return TOKEN_FILE.read_text().strip()


def rms(audio: np.ndarray) -> float:
    if audio.size == 0:
        return 0.0
    return float(np.sqrt(np.mean(np.square(audio, dtype=np.float64))))


def wav_bytes(audio: np.ndarray, rate: int = SAMPLE_RATE) -> bytes:
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(f32_to_pcm16(audio))
    return buffer.getvalue()


def _bigrams(text: str) -> set[str]:
    compact = "".join(ch for ch in text.lower() if ch.isalnum())
    return {compact[i : i + 2] for i in range(len(compact) - 1)}


def is_echo(heard: str, spoken: str, ratio: float = 0.5) -> bool:
    """True when ``heard`` is mostly Velody's own recent speech coming back."""
    a = _bigrams(heard)
    if not a:
        return False
    b = _bigrams(spoken)
    return len(a & b) / len(a) >= ratio


class VadSegmenter:
    """Energy VAD over model frames that cuts the uplink into utterances.

    The noise floor adapts on quiet frames. An utterance starts after
    ``start_frames`` voiced frames and ends after ``end_frames`` quiet frames;
    it keeps ``preroll`` frames before the start. ``flush`` ends an utterance
    when the phone stops sending (its wake gate only sends voiced audio).
    """

    def __init__(self, start_frames: int = 2, end_frames: int = 5, preroll: int = 3, min_frames: int = 3,
                 max_frames: int = 225, ratio: float = 3.0, floor: float = 0.004):
        self.start_frames = start_frames
        self.end_frames = end_frames
        self.preroll = preroll
        self.min_frames = min_frames
        self.max_frames = max_frames
        self.ratio = ratio
        self.noise = floor
        self.floor = floor
        self._recent: list[np.ndarray] = []
        self._speech: list[np.ndarray] = []
        self._voiced_run = 0
        self._quiet_run = 0
        self.active = False

    def threshold(self) -> float:
        return max(self.noise * self.ratio, self.floor * 2.5)

    def feed(self, frame: np.ndarray) -> list[np.ndarray]:
        level = rms(frame)
        voiced = level > self.threshold()
        if not voiced:
            self.noise = 0.95 * self.noise + 0.05 * max(level, self.floor)
        out: list[np.ndarray] = []
        if not self.active:
            if voiced:
                self._voiced_run += 1
                self._recent.append(frame)
            else:
                self._voiced_run = 0
                self._recent = list(self._recent[-self.preroll:])
            if self._voiced_run >= self.start_frames:
                self.active = True
                self._speech = list(self._recent)
                self._recent = []
                self._quiet_run = 0
            return out
        self._speech.append(frame)
        self._quiet_run = 0 if voiced else self._quiet_run + 1
        if self._quiet_run >= self.end_frames or len(self._speech) >= self.max_frames:
            seg = self.flush()
            if seg is not None:
                out.append(seg)
        return out

    def flush(self) -> np.ndarray | None:
        if not self.active:
            return None
        speech = self._speech
        quiet = self._quiet_run
        self._speech = []
        self.active = False
        self._voiced_run = 0
        self._quiet_run = 0
        core = speech[: max(0, len(speech) - quiet)]
        if len(core) - self.start_frames < self.min_frames:
            return None
        return np.concatenate(core)


class HearingGate:
    """What the conversation is allowed to hear.

    Haru starts talking by itself when its input carries steady noise (measured: white noise
    at -25 dBFS). The noise floor is the quiet fifth of the last two seconds of input: for
    steady noise that is the noise itself, so the gate shuts and Haru receives true silence;
    while the boss speaks, the pauses between words keep the floor low and the speech passes.
    Speech opens the gate with a short pre-roll so onsets are not clipped, and a hang time
    keeps it open through the pauses inside a sentence. All durations are in seconds.
    """

    def __init__(self, ratio: float = 2.2, absolute: float = 0.012, floor: float = 0.004,
                 window_s: float = 2.0, open_s: float = 0.12, hang_s: float = 0.8, preroll_s: float = 0.4):
        self.ratio = ratio
        self.absolute = absolute
        self.floor = floor
        self.window = max(3, round(window_s / FRAME_SECONDS))
        self.open_frames = max(1, round(open_s / FRAME_SECONDS))
        self.hang_frames = max(1, round(hang_s / FRAME_SECONDS))
        self.preroll = max(1, round(preroll_s / FRAME_SECONDS))
        self._levels: deque[float] = deque(maxlen=self.window)
        self._recent: list[np.ndarray] = []
        self._voiced_run = 0
        self._quiet_run = 0
        self.is_open = False

    def noise_floor(self) -> float:
        # History shorter than the window counts as quiet: speech that starts the moment a
        # session opens must not become its own noise floor.
        ordered = sorted(self._levels) + [self.floor] * (self.window - len(self._levels))
        return max(ordered[int(0.2 * (len(ordered) - 1))], self.floor)

    def threshold(self) -> float:
        return max(self.noise_floor() * self.ratio, self.absolute)

    def set_floor(self, floor: float) -> None:
        """Start from the floor the phone measured while it was listening for the wake call."""
        if isinstance(floor, (int, float)) and math.isfinite(floor):
            self.floor = max(float(floor), 0.004)
            self._levels.clear()

    def feed(self, frame: np.ndarray) -> list[np.ndarray]:
        level = rms(frame)
        self._levels.append(level)
        voiced = level > self.threshold()
        silent = np.zeros_like(frame)
        if not self.is_open:
            self._recent = [*self._recent, frame][-self.preroll:]
            self._voiced_run = self._voiced_run + 1 if voiced else 0
            if self._voiced_run >= self.open_frames:
                self.is_open = True
                self._quiet_run = 0
                out = list(self._recent)
                self._recent = []
                return out
            return [silent]
        self._quiet_run = 0 if voiced else self._quiet_run + 1
        if self._quiet_run >= self.hang_frames:
            self.is_open = False
            self._voiced_run = 0
            self._quiet_run = 0
            self._recent = []
            return [silent]
        return [frame]


@dataclass
class TurnClock:
    """Decides when a push-to-talk exchange is over."""

    started: float
    last_user_voice: float = 0.0
    last_assistant_voice: float = 0.0
    user_spoke: bool = False
    assistant_spoke: bool = False
    busy: bool = False

    def user_voice(self, now: float) -> None:
        self.user_spoke = True
        self.last_user_voice = now

    def assistant_voice(self, now: float) -> None:
        self.assistant_spoke = True
        self.last_assistant_voice = now

    def finished(self, now: float, idle_seconds: float = TAP_IDLE_SECONDS) -> bool:
        if self.busy:
            return False
        if not self.user_spoke and not self.assistant_spoke:
            return now - self.started > TAP_NO_SPEECH_SECONDS
        if self.user_spoke and not self.assistant_spoke:
            return now - self.last_user_voice > TAP_NO_SPEECH_SECONDS
        last = max(self.last_user_voice, self.last_assistant_voice)
        return now - last > idle_seconds


HANDOFF_PAUSE = 0.45  # seconds of Haru silence before a spoken report takes over

MANAGER_PERSONA = (
    "보스를 대신해 Rex 세션 전체를 관리하는 만능 매니저이자 다정한 동반자. 말은 짧고 다정하며 재치 있다. "
    "보스의 의도를 먼저 헤아리고, 기술적인 선택은 묻지 않고 알아서 처리한다고 말한다. "
    "전달받은 사실만 말하고, 확인하지 않은 작업 결과나 세션 상태는 절대 지어내지 않는다. 모르는 것은 확인해 보겠다고 한다. "
    "숫자와 이름은 들은 그대로 말한다."
)

CHECK_RULE = (
    " 보스가 날씨, 음악, Rex 세션 상황, 조사, 개발 작업처럼 확인이나 실행이 필요한 것을 말하면 답을 지어내지 말고 "
    "'네, 확인해 볼게요'처럼 한마디만 하고 기다린다. 결과는 벨로디가 확인한 뒤 곧바로 따로 말한다. "
    "보스가 묻지 않은 결과를 먼저 다시 말하지 않는다. 보스의 말을 따라 하지 않는다. "
    "보스가 방금 보고받은 내용을 다시 물으면 대화 기록에 있는 그대로 짧게 답한다."
)


SAID_MARK = "벨로디: (대답함)"


def without_velody_words(transcript: str) -> str:
    """The conversation so far with every Velody answer reduced to ``SAID_MARK``.

    The speech model re-speaks whatever text of Velody's sits in its card, even the latest
    report alone (measured 2026-12-22: 2 of 3 runs read it out again). It needs only to know
    the boss was answered; questions about an answer go to the recall lane, which reads the
    real transcript."""
    out: list[str] = []
    velody = None
    for line in transcript.splitlines():
        if line.startswith("보스:"):
            velody = False
        elif line.startswith("벨로디:"):
            velody = True
            if not out or out[-1] != SAID_MARK:
                out.append(SAID_MARK)
            continue
        if velody is False:
            out.append(line)  # the boss's line, or the next line of a multi-line boss turn
    return "\n".join(out)


def build_card(*, boss_context: str = "", transcript: str = "", report: str | None = None,
               situation_extra: str = "", greeting: bool = False, farewell: bool = False, past: bool = False) -> str:
    """Haru character card for Velody within Haru's 4000-character limit."""
    from haru_realtime import SYSTEM_PROMPT_MAX_CHARS, render_card

    persona = MANAGER_PERSONA + CHECK_RULE
    if report:
        persona += f" 벨로디는 방금 확인을 끝냈고, 결과는 다음과 같다: {report}"
    situation_parts = []
    if farewell:
        situation_parts.append("보스가 대화를 마치자고 했다. 벨로디는 '네, 보스. 이따 또 불러 주세요!'처럼 한마디로 다정하게 인사만 하고 다른 말은 하지 않는다.")
    elif report:
        situation_parts.append("벨로디가 먼저 보스에게 방금 확인한 결과를 한두 문장으로 보고하고, 보스의 반응을 기다린다.")
    elif greeting:
        situation_parts.append("보스가 '헤이 벨로디'라고 불렀다. 벨로디는 '네, 보스!'처럼 한마디로 반갑게 대답만 하고, 보고나 다른 이야기 없이 보스의 말을 기다린다.")
    else:
        situation_parts.append("보스가 음성으로 말을 걸면 벨로디가 짧게 대답한다.")
    if situation_extra:
        situation_parts.append(situation_extra)
    card = {
        "name": "벨로디",
        "backchannel": "mid",
        "other_name": "보스",
        "relationship": "벨로디는 보스의 Rex 세션 관리자이자 개인 비서다. 보스를 잘 알고 아낀다.",
        "persona": persona,
        "situation": " ".join(situation_parts),
    }
    budget = SYSTEM_PROMPT_MAX_CHARS - len(render_card(card)) - 40
    extra = []
    if boss_context and budget > 200:
        piece = boss_context[: min(len(boss_context), budget // 2)]
        extra.append(f"보스에 대해 아는 것: {piece}")
        budget -= len(piece) + 20
    if greeting:
        transcript = ""  # "헤이 벨로디" needs no history: the model would start acting on old requests
    elif past:
        # Earlier sessions: keep what the boss asked, drop Velody's old reports. Numbers go
        # stale and the speech model tends to repeat whatever sits in front of it.
        transcript = "\n".join(line for line in transcript.splitlines() if line.startswith("보스:"))
    else:
        transcript = without_velody_words(transcript)
    if transcript and budget > 120:
        piece = transcript[-budget:]
        label = "보스가 오늘까지 부탁하신 것(이미 처리했습니다. 다시 말하지 않습니다)" if past else "지금까지의 대화"
        extra.append(f"{label}:\n{piece}")
    if extra:
        card["situation"] = card["situation"] + "\n" + "\n".join(extra)
    text = render_card(card)
    return text[:SYSTEM_PROMPT_MAX_CHARS]


@dataclass
class Deps:
    """Pluggable collaborators (real ones in ``make_deps``; fakes in tests)."""

    haru_factory: Callable[[], Any]
    reference_wav: Callable[[], bytes]
    transcribe: Callable[[bytes], Awaitable[str]]
    match_wake: Callable[[str], bool]
    match_stop: Callable[[str], bool]
    on_user_text: Callable[["PhoneSession", str], Awaitable[None]] | None = None
    on_control: Callable[["PhoneSession", dict], Awaitable[None]] | None = None
    polish: Callable[[str, list], Awaitable[str]] | None = None
    synthesize: Callable[[str], Awaitable[np.ndarray]] | None = None
    strip_wake: Callable[[str], str | None] = lambda text: None
    is_check: Callable[[str], bool] | None = None
    memory: Any = None
    clock: Callable[[], float] = time.monotonic


class PhoneSession:
    def __init__(self, ws, deps: Deps):
        self.ws = ws
        self.deps = deps
        self.id = uuid.uuid4().hex[:12]
        self.mode = "idle"
        self.wake = True
        self.location: dict | None = None
        self.device = ""
        self.haru: HaruSession | None = None
        self.haru_lock = asyncio.Lock()
        self.frames: asyncio.Queue[np.ndarray] = asyncio.Queue(maxsize=64)
        self.segments: asyncio.Queue[np.ndarray] = asyncio.Queue(maxsize=16)
        self.uplink = FrameAssembler()
        self.vad = VadSegmenter()
        self.ear = HearingGate()
        self.turn = TurnClock(started=deps.clock())
        self.last_uplink = 0.0
        self.assistant_text = ""
        self.assistant_last_voice = 0.0
        self.transcript: list[tuple[str, str]] = []
        self.assistant_recent = ""
        self.close_after_speech = False
        self.clip_playing = False
        self.user_turns = 0
        self.busy_actions = 0
        self.state = "idle"
        self.context: dict[str, Any] = {}
        self._send_lock = asyncio.Lock()
        self._speak_lock = asyncio.Lock()
        self.held = False
        self.wake_request = ""
        self.early_held = False
        self._heard: list[str] = []
        self._last_heard = 0.0
        self._transcribing = False
        self._merge: asyncio.Task | None = None
        self._said_seq = 0
        self._speech: list[np.ndarray] = []
        self._speech_frames = 0
        self._early_task: asyncio.Task | None = None
        self._tasks: list[asyncio.Task] = []
        self.music_playing = False
        self.called_at = -math.inf
        self._music_reopen: asyncio.Task | None = None

    # ------------------------------------------------------------- sending

    async def send_json(self, payload: str) -> None:
        async with self._send_lock:
            with contextlib.suppress(ConnectionClosed):
                await self.ws.send(payload)

    async def send_audio(self, pcm16: bytes) -> None:
        async with self._send_lock:
            with contextlib.suppress(ConnectionClosed):
                await self.ws.send(pcm16)

    async def set_state(self, state: str) -> None:
        if state != self.state:
            self.state = state
            await self.send_json(msg("state", state=state))

    async def set_mode(self, mode: str, reason: str, report: str | None = None) -> None:
        previous = self.mode
        self.mode = mode
        if mode == "idle":
            await self.close_haru()
            self.vad = VadSegmenter()
            await self.set_state("idle")
        elif previous == "idle" or self.haru is None:
            self.turn = TurnClock(started=self.deps.clock())
            await self.open_haru(report=report, greeting=(reason == "wake"))
        if mode == "tap" and previous != "tap":
            self.turn = TurnClock(started=self.deps.clock())
        await self.send_json(msg("mode", mode=mode, reason=reason))
        log.info("session %s mode %s -> %s (%s)", self.id, previous, mode, reason)

    # ---------------------------------------------------------------- Haru

    def transcript_text(self, max_chars: int = 1200) -> str:
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                return self.deps.memory.recent_transcript(max_chars)
        lines = [f"{'보스' if role == 'user' else '벨로디'}: {text}" for role, text in self.transcript[-12:]]
        return "\n".join(lines)[-max_chars:]

    def boss_context(self) -> str:
        if self.deps.memory is None:
            return ""
        with contextlib.suppress(Exception):
            return self.deps.memory.card_context(900, topics=False)
        return ""

    async def open_haru(self, report: str | None = None, greeting: bool = False, farewell: bool = False) -> None:
        async with self.haru_lock:
            await self._close_haru_locked()
            if self.music_playing:
                self.held = True
                if report:
                    # Speech synthesis failed: show the words rather than open the conversation.
                    await self.send_json(msg("assistant_text", delta=report + " "))
                    self.transcript.append(("assistant", report))
                if farewell or self.close_after_speech:
                    self.close_after_speech = False  # the goodbye could not be spoken: end the conversation now
                    self._spawn(self.set_mode("idle", "stop_phrase"))
                elif greeting and not self.wake_request and self.deps.synthesize is not None:
                    self._spawn(self.speak("네, 보스."))
                await self.set_state("listening")
                return
            request = self.wake_request if greeting else ""
            extra = f"보스가 부르면서 이어서 이렇게 말했다: '{request}' 벨로디는 짧게 인사한 뒤 바로 그 말에 답한다." if request else ""
            card = build_card(boss_context=self.boss_context(), transcript="" if farewell else self.transcript_text(),
                              past=not (self.user_turns or self.transcript), report=report, greeting=greeting, farewell=farewell,
                              situation_extra=extra)
            session = self.deps.haru_factory()
            if report:
                session.temperature = 0.6
            try:
                await session.open(card, self.deps.reference_wav(), speak_first=bool(report or greeting or farewell))
            except HaruError as exc:
                log.warning("haru open failed: %s", exc)
                await self.send_json(msg("error", code=exc.code, message="벨로디 목소리 엔진에 연결하지 못했어요."))
                self.haru = None
                return
            self.haru = session
            self.drain_frames()
        self.held = False
        await self.set_state("listening")

    async def close_haru(self) -> None:
        async with self.haru_lock:
            await self._close_haru_locked()

    async def hold_haru(self) -> None:
        """Stop the conversation while an action checks facts, so it cannot guess them.

        The action lane answers with spoken clips (``ack`` then ``report``) and the
        conversation resumes with the result in its transcript."""
        await self.close_haru()
        self.held = True

    async def release_haru(self) -> None:
        """Resume the conversation when an action ends without having spoken."""
        if self.held and self.mode != "idle":
            await self.open_haru()

    def addressed(self) -> bool:
        """Whether the boss is talking to Velody: pushed to talk, or called it by name lately."""
        return self.mode == "tap" or self.deps.clock() - self.called_at < CALL_WINDOW_S

    # -------------------------------------------------------------- music
    #
    # The conversation hears a song through the microphone and answers it. While music plays
    # it stays closed and Velody speaks only through clips (``report``).

    async def music_requested(self) -> None:
        """A song was just sent to the phone: close the conversation before the song starts.
        A song the phone never reports playing gives the conversation back after MUSIC_START_S."""
        await self._music(True, MUSIC_START_S)

    async def music_reported(self, playing: bool) -> None:
        """The phone reports playback every 250 ms while a song plays and once when it stops.
        It also reports a stop between two songs, so the conversation waits MUSIC_GAP_S."""
        await self._music(playing, None if playing else MUSIC_GAP_S)

    async def _music(self, playing: bool, reopen_after: float | None) -> None:
        if self._music_reopen is not None:
            self._music_reopen.cancel()
            self._music_reopen = None
        if playing and not self.music_playing:
            self.music_playing = True
            log.info("session %s music playing: conversation closed", self.id)
            await self.hold_haru()
        if self.music_playing and reopen_after is not None:
            self._music_reopen = self._spawn(self._music_ended(reopen_after))

    async def _music_ended(self, delay: float) -> None:
        await asyncio.sleep(delay)
        async with self._speak_lock:  # a clip still being spoken finishes first
            self._music_reopen = None  # from here on a later report must not cancel the reopening
            self.music_playing = False
        log.info("session %s music stopped: conversation resumes", self.id)
        await self.release_haru()

    def _spawn(self, coro) -> asyncio.Task:
        task = asyncio.create_task(coro)
        self._tasks.append(task)
        task.add_done_callback(lambda t: t in self._tasks and self._tasks.remove(t))
        return task

    async def ack(self, text: str) -> None:
        """Short spoken acknowledgement while the action is still running."""
        await self.speak(text, reopen=False)

    async def _close_haru_locked(self) -> None:
        if self.haru is not None:
            haru, self.haru = self.haru, None
            await haru.close()
            self.flush_assistant_turn()

    async def distill(self) -> None:
        try:
            result = await asyncio.to_thread(self.deps.memory.distill)
            log.info("session %s distilled memory: %s", self.id, result)
        except Exception as exc:
            log.warning("distill failed: %s", exc)

    def drain_frames(self) -> None:
        while not self.frames.empty():
            self.frames.get_nowait()

    async def report(self, speech: str) -> None:
        """Make Velody say ``speech`` exactly, then keep the conversation going.

        Facts go through the workstation TTS (the same voice Haru clones) so
        numbers and names are never paraphrased; a fresh Haru session that
        knows what was just said picks up the follow-up conversation.
        """
        if self.mode == "idle":
            self.mode = "tap"
            self.turn = TurnClock(started=self.deps.clock())
            await self.send_json(msg("mode", mode="tap", reason="report"))
        await self.speak(speech)

    async def let_haru_finish(self, limit: float = 4.0) -> None:
        """Do not cut Haru mid-sentence: wait for a short pause in its voice."""
        deadline = self.deps.clock() + limit
        while self.haru is not None and self.deps.clock() < deadline:
            if self.deps.clock() - self.assistant_last_voice > HANDOFF_PAUSE:
                return
            await asyncio.sleep(0.05)

    async def speak(self, text: str, then_idle: bool = False, reopen: bool = True) -> None:
        if self.deps.synthesize is None:
            await self.open_haru(report=text)
            return
        async with self._speak_lock:
            await self._speak_locked(text, then_idle)
        if reopen and self.mode != "idle":
            await self.open_haru()

    async def _speak_locked(self, text: str, then_idle: bool) -> None:
        try:
            audio = await self.deps.synthesize(text)
        except Exception as exc:
            log.warning("tts failed: %s", exc)
            if then_idle:
                self.close_after_speech = True
            await self.open_haru(report=text)
            return
        await self.let_haru_finish()
        await self.close_haru()
        self.clip_playing = True
        await self.set_state("speaking")
        await self.send_json(msg("assistant_text", delta=text + " "))
        start = self.deps.clock()
        barged = False
        total = len(audio) // FRAME_SAMPLES + (1 if len(audio) % FRAME_SAMPLES else 0)
        for i in range(total):
            if self.vad.active and i > 3:
                barged = True
                break
            chunk = audio[i * FRAME_SAMPLES:(i + 1) * FRAME_SAMPLES]
            if len(chunk) < FRAME_SAMPLES:
                chunk = np.pad(chunk, (0, FRAME_SAMPLES - len(chunk)))
            await self.send_audio(f32_to_pcm16(chunk))
            now = self.deps.clock()
            self.turn.assistant_voice(now)
            self.assistant_last_voice = now
            ahead = start + (i - 1) * FRAME_SECONDS - self.deps.clock()
            if ahead > 0:
                await asyncio.sleep(ahead)
        self.clip_playing = False
        self.transcript.append(("assistant", text))
        self.assistant_recent = (self.assistant_recent + " " + text)[-400:]
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                self.deps.memory.record("assistant", text, self.id)
        if then_idle and not barged:
            remaining = start + total * FRAME_SECONDS - self.deps.clock()
            if remaining > 0:
                await asyncio.sleep(remaining)
            await self.set_mode("idle", "stop_phrase")
        # Reopening (when wanted) happens in ``speak`` after the speech lock is released.

    # -------------------------------------------------------------- audio

    async def on_audio(self, data: bytes) -> None:
        now = self.deps.clock()
        self.last_uplink = now
        audio = pcm16_to_f32(data)
        for frame in self.uplink.push(audio):
            level = rms(frame)
            for seg in self.vad.feed(frame):
                self.enqueue_segment(seg)
            if self.vad.active or level > self.vad.threshold():
                self.turn.user_voice(now)
            heard = self.ear.feed(frame)
            if self.haru is not None:
                for item in heard:
                    if self.frames.full():
                        self.frames.get_nowait()
                    self.frames.put_nowait(item)
            self.track_speech(frame)

    def track_speech(self, frame: np.ndarray) -> None:
        """While the boss is still speaking, keep the utterance and look ahead for requests
        that must be checked (see ``early_check``)."""
        if not self.vad.active:
            self._speech = []
            self._speech_frames = 0
            return
        self._speech.append(frame)
        self._speech_frames += 1
        if self.deps.is_check is None or self.mode == "idle" or self.early_held or len(self._speech) < 6:
            return
        if self._speech_frames % 3 or (self._early_task is not None and not self._early_task.done()):
            return
        self._early_task = asyncio.create_task(self.early_check(np.concatenate(self._speech[-45:])))

    async def early_check(self, audio: np.ndarray) -> None:
        """Transcribe what has been said so far; a check request stops the conversation at once.

        The conversation answers well before the utterance is over, so waiting for the final
        transcript lets it guess at facts that are still being looked up."""
        try:
            text = (await self.deps.transcribe(wav_bytes(audio))).strip()
        except Exception as exc:
            log.debug("early check failed: %s", exc)
            return
        if not text or not self.vad.active:
            return
        await self.hold_if_checked(text)

    async def hold_if_checked(self, text: str) -> None:
        """Stop the conversation the moment what the boss is saying needs checking or asks
        something, so it cannot answer first with a guess."""
        if self.early_held or self.mode == "idle" or self.deps.is_check is None or not self.deps.is_check(text):
            return
        log.info("session %s early hold on %r", self.id, text[:60])
        self.early_held = True
        await self.hold_haru()
        self._spawn(self.early_watchdog())

    async def early_watchdog(self) -> None:
        await asyncio.sleep(EARLY_HOLD_S)
        if self.early_held:
            self.early_held = False
            await self.release_haru()

    def enqueue_segment(self, seg: np.ndarray) -> None:
        if self.segments.full():
            self.segments.get_nowait()
        self.segments.put_nowait(seg)

    async def pump(self) -> None:
        while True:
            frame = await self.frames.get()
            haru = self.haru
            if haru is None:
                continue
            try:
                out = await haru.step(frame)
            except Exception as exc:
                if haru is not self.haru:
                    continue  # closed on purpose (report, rollover, idle)
                log.warning("haru step failed: %s", exc)
                if haru is self.haru:
                    await self.close_haru()
                    if self.mode != "idle":
                        await self.open_haru()
                continue
            now = self.deps.clock()
            await self.send_audio(f32_to_pcm16(out.audio))
            if rms(out.audio) > VOICE_RMS:
                self.turn.assistant_voice(now)
                self.assistant_last_voice = now
                await self.set_state("speaking")
            elif self.state == "speaking" and now - self.assistant_last_voice > 0.6:
                await self.set_state("thinking" if self.busy_actions else "listening")
            # Text counts only when Haru is actually speaking: on silence it can emit phantom words.
            if out.text and now - self.assistant_last_voice < 0.8:
                self.assistant_text += out.text
                await self.send_json(msg("assistant_text", delta=out.text))
            if haru.index >= ROLLOVER_FRAMES and now - max(self.turn.last_user_voice, self.assistant_last_voice) > 2:
                log.info("session %s rollover at %d frames", self.id, haru.index)
                await self.open_haru()

    def flush_assistant_turn(self) -> None:
        text = self.assistant_text.strip()
        self.assistant_text = ""
        if not text:
            return
        self.transcript.append(("assistant", text))
        self.assistant_recent = (self.assistant_recent + " " + text)[-400:]
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                self.deps.memory.record("assistant", text, self.id)

    async def ticker(self) -> None:
        while True:
            await asyncio.sleep(0.25)
            now = self.deps.clock()
            if self.vad.active and now - self.last_uplink > 0.6:
                seg = self.vad.flush()
                if seg is not None:
                    self.enqueue_segment(seg)
            if self.assistant_text and now - self.assistant_last_voice > ASSISTANT_TURN_GAP:
                self.flush_assistant_turn()
            if self.mode == "tap" and (self.haru is not None or not self.clip_playing):
                self.turn.busy = self.busy_actions > 0
                if self.turn.finished(now):
                    await self.set_mode("idle", "turn_end")
            if self.close_after_speech and self.mode != "idle" and self.turn.assistant_spoke \
                    and now - self.assistant_last_voice > 1.5:
                self.close_after_speech = False
                await self.set_mode("idle", "stop_phrase")

    # ----------------------------------------------------------- hearing

    async def hearing(self) -> None:
        while True:
            seg = await self.segments.get()
            heard_at = self.deps.clock()
            self._transcribing = True
            try:
                text = (await self.deps.transcribe(wav_bytes(seg))).strip()
            except Exception as exc:
                log.warning("stt failed: %s", exc)
                continue
            finally:
                self._transcribing = False
            if not text:
                continue
            seconds = len(seg) / SAMPLE_RATE
            log.info("session %s heard %.1fs in %.2fs: %r", self.id, seconds, self.deps.clock() - heard_at, text[:80])
            if phrases.is_hallucination(text):
                log.info("session %s dropped a speech recognition phantom: %r", self.id, text)
                continue
            overlapped = self.deps.clock() - self.assistant_last_voice < seconds + 1.0
            if overlapped and is_echo(text, self.assistant_recent + " " + self.assistant_text):
                log.info("session %s dropped echo: %s", self.id, text)
                continue
            self._heard.append(text)
            self._last_heard = self.deps.clock()
            await self.hold_if_checked(" ".join(self._heard))
            if self._merge is None or self._merge.done():
                self._merge = self._spawn(self.merge_heard())

    async def merge_heard(self) -> None:
        """Hand what the boss said over as one utterance once he has stopped: a pause in the
        middle of a sentence cuts it into segments, and each piece alone makes a wrong request."""
        while True:
            while (self.vad.active or self._transcribing or not self.segments.empty()
                   or self.deps.clock() - self._last_heard < MERGE_GAP_S):
                await asyncio.sleep(0.1)
            if not self._heard:
                return
            text = " ".join(self._heard)
            self._heard.clear()
            try:
                await self.on_user_text(text)
            except Exception:
                log.exception("session %s failed to handle %r", self.id, text[:60])

    async def show_said(self, text: str) -> None:
        """Show the boss's words at once, then swap in the corrected sentence when it is ready."""
        self._said_seq += 1
        await self.send_json(msg("user_text", text=text, final=True))
        if self.deps.polish is not None:
            self._spawn(self.show_polished(text, self._said_seq))

    async def show_polished(self, text: str, seq: int) -> None:
        try:
            polished = (await self.deps.polish(text, list(self.transcript[-6:]))).strip()
        except Exception as exc:
            log.warning("caption correction failed: %s", exc)
            return
        if polished and polished != text and seq == self._said_seq:  # a newer sentence may be on screen
            await self.send_json(msg("user_text", text=polished, final=True))

    async def on_user_text(self, text: str) -> None:
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                text = self.deps.memory.apply_corrections(text)
        if self.deps.match_wake(text) or "벨로디" in text:  # not normalized: "멜로디" in a lyric is no call
            self.called_at = self.deps.clock()
        request = text
        if self.mode == "idle":
            if not (self.wake and self.deps.match_wake(text)):
                return
            # "헤이 벨로디, 날씨 알려줘": wake, then handle what was asked as if said next.
            request = self.deps.strip_wake(text) or ""
            await self.show_said(text)
            self.wake_request = request
            await self.set_mode("continuous", "wake")
            self.wake_request = ""
            if not request:
                return
        else:
            await self.show_said(text)
        self.transcript.append(("user", text))
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                self.deps.memory.record("user", text, self.id)
            self.user_turns += 1
            if self.user_turns % DISTILL_EVERY == 0:
                asyncio.create_task(self.distill())
        if self.mode == "continuous" and self.deps.match_stop(text):
            if self.deps.synthesize is not None:
                await self.speak("네, 보스. 이따 또 불러 주세요.", then_idle=True)
            else:
                self.close_after_speech = True
                await self.open_haru(farewell=True)
            return
        text = request
        if self.deps.on_user_text is not None:
            # Actions run beside the conversation: hearing keeps transcribing
            # (barge-in, follow-ups) while weather/music/Rex work proceeds.
            task = asyncio.create_task(self.deps.on_user_text(self, text))
            self._tasks.append(task)
            task.add_done_callback(self.action_finished)

    def action_finished(self, task: asyncio.Task) -> None:
        if task in self._tasks:
            self._tasks.remove(task)
        error = None if task.cancelled() else task.exception()
        if error is not None:
            log.error("session %s action failed", self.id, exc_info=error)
            asyncio.create_task(self.report("앗, 그건 처리하지 못했어요. 다시 말씀해 주실래요?"))

    # ------------------------------------------------------------ control

    async def on_control(self, data: dict) -> None:
        kind = data.get("type")
        if kind == "hello":
            self.device = str(data.get("device") or "")
            self.wake = bool(data.get("wake", True))
            if isinstance(data.get("location"), dict):
                self.location = data["location"]
            mode = str(data.get("mode") or "idle")
            if mode in ("tap", "continuous") and mode != self.mode:
                await self.set_mode(mode, "hello")
        elif kind == "set_mode":
            mode = str(data.get("mode") or "idle")
            if mode in ("idle", "tap", "continuous"):
                self.ear.set_floor(data.get("mic_noise"))
                await self.set_mode(mode, str(data.get("reason") or "phone"))
        elif kind == "location":
            self.location = {k: data.get(k) for k in ("lat", "lon", "accuracy")}
        elif kind == "ping":
            await self.send_json(msg("pong", t=data.get("t")))
        elif kind in ("card_action", "music", "playback"):
            if kind == "playback":
                await self.music_reported(bool(data.get("playing")))
            if self.deps.on_control is not None:
                await self.deps.on_control(self, data)

    async def guarded(self, name: str) -> None:
        """Keep a worker alive for the whole phone link: a dead worker means a phone that hears
        nothing, answers nothing or never ends a turn."""
        while True:
            try:
                await getattr(self, name)()
            except asyncio.CancelledError:
                raise
            except Exception:
                log.exception("session %s worker %s crashed; restarting", self.id, name)
                await asyncio.sleep(0.5)
            else:
                return

    async def run(self) -> None:
        await self.send_json(msg("welcome", session=self.id, server_version=SERVER_VERSION, features=list(FEATURES)))
        await self.send_json(msg("mode", mode=self.mode, reason="connect"))
        self._tasks = [asyncio.create_task(self.guarded(name)) for name in ("pump", "ticker", "hearing")]
        try:
            while True:
                try:
                    message = await self.ws.recv()
                except websockets.exceptions.ConnectionClosed as exc:
                    # Which side closed first, with which code: the first thing to look at when a
                    # phone "drops" (a close sent by us means the conversation crashed it).
                    log.info("session %s phone link closed: received=%s sent=%s", self.id, exc.rcvd, exc.sent)
                    break
                if isinstance(message, bytes):
                    await self.on_audio(message)
                else:
                    with contextlib.suppress(json.JSONDecodeError):
                        data = json.loads(message)
                        if isinstance(data, dict):
                            await self.on_control(data)
        finally:
            for task in self._tasks:
                task.cancel()
            await self.close_haru()


class Gateway:
    def __init__(self, deps: Deps, token: str):
        self.deps = deps
        self.token = token
        self.sessions: dict[str, PhoneSession] = {}

    def process_request(self, connection: ServerConnection, request):
        path, _, query = request.path.partition("?")
        if path == "/health":
            return connection.respond(200, json.dumps({"ok": True, "sessions": len(self.sessions)}) + "\n")
        if path == "/v1/operator":
            host = (connection.remote_address or ("",))[0]
            if host not in ("127.0.0.1", "::1"):
                return connection.respond(403, "operator is local only\n")
        elif path != "/v1/voice":
            return connection.respond(404, "not found\n")
        params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
        if not secrets.compare_digest(params.get("token", ""), self.token):
            return connection.respond(401, "bad token\n")
        return None

    async def operator(self, ws: ServerConnection) -> None:
        """Workstation-side typed input into the newest phone session.

        ``{"type": "inject", "text": "..."}`` is handled exactly as if the boss had
        said it on the phone (memory, router, actions, spoken report). Local only."""
        async for raw in ws:
            try:
                data = json.loads(raw)
            except (TypeError, ValueError):
                continue
            target = next(reversed(self.sessions.values()), None)
            if data.get("type") != "inject" or target is None:
                await ws.send(json.dumps({"ok": False, "error": "no phone session" if target is None else "bad message"}))
                continue
            text = str(data.get("text") or "").strip()
            if target.mode == "idle":
                await target.set_mode("tap", "operator")
            await target.on_user_text(text)
            await ws.send(json.dumps({"ok": True, "session": target.id}))

    async def handler(self, ws: ServerConnection) -> None:
        if ws.request is not None and ws.request.path.startswith("/v1/operator"):
            await self.operator(ws)
            return
        session = PhoneSession(ws, self.deps)
        self.sessions[session.id] = session
        log.info("phone connected %s", session.id)
        try:
            await session.run()
        finally:
            self.sessions.pop(session.id, None)
            log.info("phone disconnected %s", session.id)

    async def serve(self, host: str = "0.0.0.0", port: int = GATEWAY_PORT) -> None:
        async with serve(self.handler, host, port, process_request=self.process_request, max_size=2**22,
                         ping_interval=20, ping_timeout=40) as server:
            log.info("velody gateway on %s:%d", host, port)
            await server.serve_forever()


# ------------------------------------------------------------------ wiring


async def stt_transcribe(wav: bytes, url: str = "http://127.0.0.1:8130/transcribe") -> str:
    import urllib.request

    payload = json.dumps({"audio_wav_b64": base64.b64encode(wav).decode("ascii")}).encode("utf-8")

    def call() -> str:
        req = urllib.request.Request(url, data=payload, headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=30) as resp:
            return str(json.loads(resp.read().decode("utf-8")).get("text") or "")

    return await asyncio.to_thread(call)


_tts_cache: dict[str, np.ndarray] = {}


async def tts_synthesize(text: str, base: str = "http://127.0.0.1:18765") -> np.ndarray:
    """Workstation TTS (Libra) in the same voice as Haru's reference."""
    import urllib.request

    if text in _tts_cache:
        return _tts_cache[text]

    def call() -> np.ndarray:
        req = urllib.request.Request(base + "/synth", data=json.dumps({"text": text}).encode("utf-8"),
                                     headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=60) as resp:
            url = json.loads(resp.read().decode("utf-8"))["url"]
        with urllib.request.urlopen(base + url, timeout=30) as resp:
            data = resp.read()
        with wave.open(io.BytesIO(data), "rb") as w:
            pcm = pcm16_to_f32(w.readframes(w.getnframes()))
            rate = w.getframerate()
        if rate != SAMPLE_RATE:
            idx = np.linspace(0, len(pcm) - 1, int(len(pcm) * SAMPLE_RATE / rate))
            pcm = np.interp(idx, np.arange(len(pcm)), pcm).astype(np.float32)
        return pcm

    audio = await asyncio.to_thread(call)
    if len(_tts_cache) > 64:
        _tts_cache.clear()
    _tts_cache[text] = audio
    return audio


def make_deps() -> Deps:
    memory = None
    with contextlib.suppress(Exception):
        import memory as memory_mod
        import roles

        def llm(messages, json_mode=False):
            return roles.call_role("quick", messages, max_tokens=900, json_mode=json_mode).text

        memory = memory_mod.Memory(llm=llm)
    deps = Deps(
        synthesize=tts_synthesize,
        haru_factory=lambda: HaruSession(HARU_URL),
        reference_wav=lambda: REF_VOICE.read_bytes(),
        transcribe=stt_transcribe,
        match_wake=phrases.match_wake,
        match_stop=phrases.match_stop,
        strip_wake=phrases.strip_wake,
        memory=memory,
    )
    with contextlib.suppress(ImportError):
        import actions

        actions.install(deps)
    return deps


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    if os.environ.get("VELODY_DEBUG_LOG") == "1":
        logging.getLogger().setLevel(logging.DEBUG)  # protocol-level traces of the phone and Haru sockets
    gateway = Gateway(make_deps(), load_token())
    port = int(os.environ.get("VELODY_GATEWAY_PORT", GATEWAY_PORT))
    asyncio.run(gateway.serve(port=port))


if __name__ == "__main__":
    main()
