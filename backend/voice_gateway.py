#!/usr/bin/env python3
"""Velody voice gateway: phone <-> Haru full-duplex bridge with ears and hands.

One WebSocket per phone (see ``protocol.py``). The gateway

- streams the phone microphone into a Haru realtime session and Haru's voice
  back to the phone (Haru is input-driven: one model frame per user frame);
- runs its own voice-activity segmentation on the uplink and transcribes each
  utterance with the workstation STT, which drives the wake phrase, the stop
  phrase, memory and the intent router;
- turns intents into actions (``actions.py``) whose results reach the phone's
  screen through the stage server and the boss's ears as spoken clips in the
  voice Haru clones, so facts are never paraphrased;
- lets Haru be heard only when the boss really said something: it also answers
  noise, music and other people.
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
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Awaitable, Callable

import numpy as np
import websockets
from websockets.asyncio.server import ServerConnection, serve
from websockets.exceptions import ConnectionClosed

from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, FrameAssembler, HaruError, HaruSession, f32_to_pcm16, pcm16_to_f32
import phrases
import side_talk
from protocol import FEATURES, GATEWAY_PORT, SERVER_VERSION, TAP_IDLE_SECONDS, Pressed, msg
from side_talk import WAIT_FRAMES, SideTalk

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
EARLY_FIRST_FRAMES = 11  # no look-ahead before the boss has spoken 1.5 s
EARLY_EVERY_FRAMES = 9  # then one look-ahead per 1.2 s of speech (#89: one recognition per 3 frames starved the finals)
MUSIC_GAP_S = 3.0  # between two songs the phone reports a stop; the conversation reopens only after this
MUSIC_START_S = 15.0  # a song sent to the phone that never plays gives the conversation back after this
CALL_WINDOW_S = 15.0  # while music plays, small talk is answered this long after the boss calls Velody by name
MERGE_GAP_S = 0.8  # a pause shorter than this keeps the boss's words in one request
VOICE_RMS = 0.012
DISTILL_EVERY = 6
WITHHELD_FRAMES = 15  # two seconds of Haru's voice wait for recognition, no more
INVITATION_S = 6.0  # Haru may start to speak this long after the boss's words
REPEAT_S = 120.0  # within this time Velody does not say the same sentence again
STEER_S = 90.0  # how long a background fact ("the song is starting") is news for the conversation
GOODBYES = ("네, 보스. 이따 또 불러 주세요.", "네, 쉬고 있을게요. 언제든 부르세요.")
GREETINGS = ("네, 보스.", "네, 듣고 있어요.")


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


@dataclass
class Question:
    """A question with buttons that waits for the boss (#86). Haru stays open and muted meanwhile."""

    id: str
    text: str
    buttons: list[dict]  # [{"label": str, "answer": str}]
    future: asyncio.Future
    posted_at: float  # only speech that begins after this may answer


QUESTION_TTL_S = 180.0  # a question nobody answers expires quietly
BARE_STOPS = ("그만", "그만해", "그만해요", "그만하세요", "그만해줘", "대화종료")  # to a waiting question: no, and stop
REPORT_START_S = INVITATION_S + 1.0  # a report Haru should speak itself has this long to begin before it is given up
SOUND_MIN_S = 1.0  # sound that played this long over his words makes them not surely his; a shorter ad does not
ECHO_LEAD_S = 0.2  # his last voiced frame at least this long ago: he has stopped, and what follows is her echo
ECHO_TAIL_S = 1.0  # without a playback reference: words that end this close to Velody's own voice are it coming back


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
    "'네, 확인해 볼게요'처럼 한마디만 하고 기다린다. 결과는 슬라임이 확인한 뒤 곧바로 따로 말한다. "
    "보스가 묻지 않은 결과를 먼저 다시 말하지 않는다. 보스의 말을 따라 하지 않는다. "
    "보스가 방금 보고받은 내용을 다시 물으면 대화 기록에 있는 그대로 짧게 답한다."
)


SAID_MARK = "슬라임: (대답함)"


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
        elif line.startswith(("슬라임:", "벨로디:")):
            velody = True
            if not out or out[-1] != SAID_MARK:
                out.append(SAID_MARK)
            continue
        if velody is False:
            out.append(line)  # the boss's line, or the next line of a multi-line boss turn
    return "\n".join(out)


def build_card(*, boss_context: str = "", transcript: str = "", report: str | None = None,
               situation_extra: str = "", greeting: bool = False, farewell: bool = False, past: bool = False,
               steering: str = "") -> str:
    """Haru character card for Velody within Haru's 4000-character limit."""
    from haru_realtime import SYSTEM_PROMPT_MAX_CHARS, render_card

    persona = MANAGER_PERSONA + CHECK_RULE
    if report:
        persona += f" 슬라임은 방금 확인을 끝냈고, 결과는 다음과 같다: {report}"
    situation_parts = []
    if farewell:
        situation_parts.append("보스가 대화를 마치자고 했다. 슬라임은 '네, 보스. 이따 또 불러 주세요!'처럼 한마디로 다정하게 인사만 하고 다른 말은 하지 않는다.")
    elif report:
        situation_parts.append("슬라임이 먼저 보스에게 방금 확인한 결과를 한두 문장으로 보고하고, 보스의 반응을 기다린다.")
    elif greeting:
        situation_parts.append("보스가 '헤이 슬라임'라고 불렀다. 슬라임은 '네, 보스!'처럼 한마디로 반갑게 대답만 하고, 보고나 다른 이야기 없이 보스의 말을 기다린다.")
    else:
        situation_parts.append("보스가 음성으로 말을 걸면 슬라임이 짧게 대답한다.")
    if situation_extra:
        situation_parts.append(situation_extra)
    card = {
        "name": "슬라임",
        "backchannel": "mid",
        "other_name": "보스",
        "relationship": "슬라임은 보스의 Rex 세션 관리자이자 개인 비서다. 보스를 잘 알고 아낀다.",
        "persona": persona,
        "situation": " ".join(situation_parts),
    }
    budget = SYSTEM_PROMPT_MAX_CHARS - len(render_card(card)) - 40
    extra = []
    if steering and budget > 160:
        piece = steering[: min(len(steering), budget // 3)]
        extra.append(f"뒤에서 확인한 최근 사실(대화를 이어가며 참고):\n{piece}")
        budget -= len(piece) + 30
    if boss_context and budget > 200:
        piece = boss_context[: min(len(boss_context), budget // 2)]
        extra.append(f"보스에 대해 아는 것: {piece}")
        budget -= len(piece) + 20
    if greeting:
        transcript = ""  # "헤이 슬라임" needs no history: the model would start acting on old requests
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
    on_start: Callable[[], None] | None = None  # called once on the running loop
    strip_wake: Callable[[str], str | None] = lambda text: None
    is_check: Callable[[str], bool] | None = None
    memory: Any = None
    clock: Callable[[], float] = time.monotonic
    to_stage: Callable[[dict], None] | None = None  # a waiting question goes to the stage server through this
    for_her: Callable[[str, list, bool], Awaitable[bool]] | None = None  # a quick look at whether words are for Velody (``side_talk``)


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
        self.vad = self._new_vad()
        self.ear = HearingGate()
        self.turn = TurnClock(started=deps.clock())
        self.last_uplink = 0.0
        self.assistant_text = ""
        self.assistant_last_voice = 0.0
        self.transcript: list[tuple[str, str]] = []
        self.assistant_recent = ""
        self.close_after_speech = False
        self.clip_playing = False
        self._cut = False  # the boss cut the clip that is being spoken
        self.user_turns = 0
        self.busy_actions = 0
        self.state = "idle"
        self.context: dict[str, Any] = {}
        self._send_lock = asyncio.Lock()
        self._speak_lock = asyncio.Lock()
        self.held = False
        self.holding = False  # an action asked to hold the conversation (#87)
        self._opening = False  # a session is being opened: do not open another one meanwhile
        self.wake_request = ""
        self.early_held = False
        self._heard: list[str] = []
        self._last_heard = 0.0
        self._transcribing = False
        self._merge: asyncio.Task | None = None
        self._said_seq = 0
        self._shown = ""
        self._speech: list[np.ndarray] = []
        self._speech_frames = 0
        self._early_frame = 0  # the utterance frame the last look-ahead went out on
        self._early_task: asyncio.Task | None = None
        self._tasks: list[asyncio.Task] = []
        self.sounds: set[str] = set()  # "music", "video": what plays on the phone
        self.closed = False
        self.connected_at = self.last_active = time.monotonic()
        self.said = ""
        self.said_at = -math.inf
        self.invited_at = -math.inf
        self._haru_voice_at = -math.inf
        self._withheld: list[Any] = []  # Haru's voice until it is known whether the boss said anything
        self._hushed = False  # Haru is saying something nobody asked for
        self._quiet_frames = 0
        self._behind = 0  # frames the phone plays late after withheld ones were let go
        self._early_words: deque[str] = deque(maxlen=5)  # Haru's text runs a little ahead of its voice
        self.called_at = -math.inf
        self._sound_ends: dict[str, asyncio.Task] = {}
        self.steering: list[tuple[float, str]] = []
        self.question: Question | None = None
        self._heard_began = 0.0  # when the words waiting in ``_heard`` began
        self._heard_over = False  # whether anything played on the phone while they were heard
        self._began: deque[float] = deque()  # of the segments waiting in ``segments``, in step with them
        self._ended: deque[float] = deque()  # when each of them stopped speaking (its last voiced frame)
        self._over: deque[bool] = deque()  # whether music or a video played while each of them was heard
        self._sound_frames = 0  # frames of his segment heard while music or a video played
        self._voiced_frames = 0  # his voiced frames since the utterance began
        self._remute_task: asyncio.Task | None = None  # the one watcher that mutes again after Haru's own report
        self._voice_marks: deque[float] = deque()  # when Velody's voice was last heard, frame by frame (3 s)
        self._voiced_since = 0.0
        self._voiced_at = 0.0  # the last frame that carried his voice
        self.aecho = False  # the phone cancels Velody's own voice with its playback reference
        self.side = SideTalk(self)
        self._aecho_declared = False  # ... said so for a conversation in hello; a report of its real state replaces it

    @staticmethod
    def _new_vad() -> VadSegmenter:
        return VadSegmenter()

    @property
    def music_playing(self) -> bool:
        return bool(self.sounds)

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
        self.side.begins(reason)
        if mode == "idle":
            await self.end_question(None)
            await self.close_haru()
            self.vad = self._new_vad()
            await self.set_state("idle")
        elif previous == "idle" or self.haru is None:
            self.turn = TurnClock(started=self.deps.clock())
            if self.busy_actions:
                await self.hold_haru()  # an answer is on its way; the conversation opens after it
            else:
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
        lines = [f"{'보스' if role == 'user' else '슬라임'}: {text}" for role, text in self.transcript[-12:]]
        return "\n".join(lines)[-max_chars:]

    def boss_context(self) -> str:
        if self.deps.memory is None:
            return ""
        with contextlib.suppress(Exception):
            return self.deps.memory.card_context(900, topics=False)
        return ""

    def steer(self, text: str) -> None:
        """Remember a background fact for a while, so the next Omni card carries it as context."""
        text = (text or "").strip()
        if not text:
            return
        self.steering.append((time.time(), text))
        self.steering = self.steering[-6:]

    def unsteer(self, needle: str) -> None:
        """Retract the notes about something that did not happen (a song that could not be fetched)."""
        if needle:
            self.steering = [(at, text) for at, text in self.steering if needle not in text]

    def steered(self) -> str:
        """What was learned lately: a song said to be starting is no news once it has played."""
        now = time.time()
        return "\n".join(text for at, text in self.steering if now - at < STEER_S)

    @property
    def quiet(self) -> bool:
        """Whether the live conversation is muted: Haru hears silence and nothing it says reaches the phone."""
        return self.held or self.clip_playing

    async def open_haru(self, report: str | None = None, greeting: bool = False, farewell: bool = False) -> None:
        if (self.haru is not None or self._opening) and not (report or greeting or farewell):
            # One session for the whole conversation (#87): resuming only lifts the mute. A session is rebuilt
            # only when its card must change (a spoken report, a greeting, a farewell) or at the rollover.
            if self._opening:
                return  # the session being opened ends muted or not by what is asked for then
            if self.quiet:  # already hearing (a session just rebuilt to speak a report): nothing to resume
                if not self.holding and not self.music_playing and not self.question_waits():
                    self.resume_session()
            await self.set_state("listening")
            return
        async with self.haru_lock:
            if self.haru is not None and not (report or greeting or farewell):
                # The rollover rebuilt the session while this call waited for the lock: use it, open no third one
                self.held = ((self.holding or self.music_playing or self.question_waits())
                            and not (report or farewell))
                self.drain_frames()
                await self.set_state("listening")
                return
            await self._close_haru_locked()
            if self.closed:
                return  # the phone has gone: nobody would ever close this conversation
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
                    self._spawn(self.speak(phrases.another(GREETINGS, self.said)))
                await self.set_state("listening")
                return
            request = self.wake_request if greeting else ""
            extra = f"보스가 부르면서 이어서 이렇게 말했다: '{request}' 슬라임은 짧게 인사한 뒤 바로 그 말에 답한다." if request else ""
            card = build_card(boss_context=self.boss_context(), transcript="" if farewell else self.transcript_text(),
                              past=not (self.user_turns or self.transcript), report=report, greeting=greeting, farewell=farewell,
                              situation_extra=extra, steering=self.steered())
            session = self.deps.haru_factory()
            self._opening = True
            if report:
                session.temperature = 0.6
            try:
                await session.open(card, self.deps.reference_wav(), speak_first=bool(report or greeting or farewell))
            except Exception as exc:  # a refused handshake, a drop before the first frame, a crash
                log.warning("haru open failed: %s", exc)
                await self.send_json(msg("error", code=exc.code if isinstance(exc, HaruError) else "engine", message="슬라임 목소리 엔진에 연결하지 못했어요."))
                self.haru = None
                return
            finally:
                self._opening = False
            self.haru = session
            self._withheld.clear()
            self._hushed = False
            if report or greeting or farewell:
                self.invited_at = self.deps.clock()
            self.drain_frames()
        # A session opened by the rollover or after a failure keeps the mute an action asked for. A spoken report or
        # a farewell is the answer itself and is heard whatever an action asked for.
        self.held = ((self.holding or self.music_playing or self.question_waits())
                    and not (report or farewell))
        self._opening = False
        await self.set_state("listening")

    def resume_session(self) -> None:
        """Lift the mute on the live session. What Haru began to say into the mute is dropped until it
        has paused: the boss must not hear a guess from its middle, nor the words held back before a clip."""
        self.held = False
        self._withheld.clear()
        self._behind = 0
        self._hushed, self._quiet_frames = True, 0
        self.invited_at = -math.inf  # the boss's last words were answered by the clip: Haru speaks when he does
        self.drain_frames()

    async def close_haru(self) -> None:
        async with self.haru_lock:
            await self._close_haru_locked()

    async def hold_haru(self) -> None:
        """Stop the conversation while an action checks facts, so it cannot guess them.

        The action lane answers with spoken clips (``ack`` then ``report``) and the
        conversation resumes when the work is done.

        The Haru session stays open (#87): it is muted meanwhile, so it hears silence and nothing it
        says reaches the phone, and it resumes with the same memory of the talk."""
        self.held = True
        self.holding = True
        self.drain_frames()
        self.flush_assistant_turn()
        await self.rest()

    async def rest(self) -> None:
        """What Velody is doing while neither she nor Haru speaks."""
        if self.mode != "idle":
            await self.set_state("thinking" if self.busy_actions or self.early_held else "listening")

    async def release_haru(self, action_done: bool = True) -> None:
        """Resume the conversation once nothing is being worked on any more. While Velody speaks, whoever
        lets her speak does this afterwards, or Haru would talk into her words."""
        if not action_done and self.context.get("working"):
            return  # an acknowledgement after a clip: the action that asked for the hold is still registered
        if self.busy_actions:
            return  # an action is still running: it releases the hold when it is done
        self.holding = False
        if self.held and self.mode != "idle" and not self.busy_actions and not self._speak_lock.locked():
            if self.question_waits():
                await self.rest()  # the phone must not stay on "thinking" while the question waits for his answer
                return
            await self.open_haru()

    def addressed(self) -> bool:
        """Whether the boss is talking to Velody: pushed to talk, or called it by name lately."""
        return self.mode == "tap" or self.deps.clock() - self.called_at < CALL_WINDOW_S

    def question_waits(self) -> bool:
        """Whether a question (``ask``) still waits for the boss's answer. The conversation stays muted
        so Haru cannot talk over the question or his yes."""
        return self.question is not None

    # --------------------------------------------------------- questions

    async def ask(self, text: str, buttons: list[dict], ttl_s: float = QUESTION_TTL_S) -> str | None:
        """Put a question with buttons to the boss and wait for his answer (#86).

        The question is shown on the phone and on the stage; Haru stays open on this session and is muted
        meanwhile, so nothing is asked again by voice. Resolves with the ``answer`` of the button he
        touched, as ``Pressed``, or with what he said in reply, or None when the question expires, is stopped, the
        conversation goes idle, the phone drops or a newer question replaces it."""
        if self.closed or self.mode == "idle":
            return None
        buttons = [{"label": str(b.get("label") or b.get("answer") or "").strip(),
                    "answer": str(b.get("answer") or "").strip()} for b in buttons if str(b.get("answer") or "").strip()]
        question = Question(uuid.uuid4().hex[:12], text, buttons, asyncio.get_running_loop().create_future(),
                            self.deps.clock())
        # The new question takes the place of the old one before anything is awaited: nothing may end up waiting
        # that nobody holds (an older ``end_question`` still sending its ``done`` would otherwise overwrite it).
        older, self.question = self.question, question
        self._spawn(self._question_expires(question.id, ttl_s))
        log.info("session %s asks %r with %d buttons", self.id, text[:60], len(buttons))
        try:
            if older is not None:
                await self.end_question(None, older)
            if self.question is not question:
                return question.future.result()  # ended while an older one was put down: nothing of it is shown
            await self.send_json(msg("question", id=question.id, text=text, buttons=buttons))
            self._to_stage({"type": "question", "device": self.device, "id": question.id, "text": text,
                            "buttons": buttons, "ttl_s": ttl_s})
            if self.closed or self.mode == "idle":  # the phone or the conversation went meanwhile
                await self.end_question(None)
                return None
            await self.hold_haru()
            return await question.future
        except asyncio.CancelledError:
            await self.end_question(None, question)  # whoever asked is gone: its own question must not stay up
            raise

    def _to_stage(self, message: dict) -> None:
        if self.deps.to_stage is not None:
            with contextlib.suppress(Exception):
                self.deps.to_stage(message)

    async def _question_expires(self, question_id: str, ttl_s: float) -> None:
        await asyncio.sleep(ttl_s)
        if self.question is not None and self.question.id == question_id:
            log.info("session %s question %s expired", self.id, question_id)
            await self.end_question(None)

    async def end_question(self, answer: str | None, question: Question | None = None) -> None:
        """End the pending question with ``answer`` (None: it is over without one) and clear the screens.
        ``question``: the one to end when it is not (or no longer) the pending one."""
        if question is None or self.question is question:
            question, self.question = self.question, None
        if question is None:
            return
        if not question.future.done():
            question.future.set_result(answer)
        await self.send_json(msg("question", id=question.id, done=True))
        self._to_stage({"type": "question", "device": self.device, "id": question.id, "done": True})
        if not self.closed:
            await self.release_haru()

    async def on_answer(self, data: dict) -> None:
        """A button of the pending question was touched. The answer is bound to that question: one that
        names a question already ended is dropped, and so is anything that is not one of its buttons."""
        question = self.question
        answer = str(data.get("answer") or "").strip()
        if question is None or data.get("id") != question.id:
            log.info("session %s dropped an answer to an ended question: %r", self.id, answer[:60])
            return
        if answer not in {button["answer"] for button in question.buttons}:
            log.info("session %s dropped an answer that is not a button of the question: %r", self.id, answer[:60])
            return
        log.info("session %s question %s answered by touch: %r", self.id, question.id, answer[:60])
        self.transcript.append(("user", answer))  # the conversation knows what he chose; it is not speech
        await self.end_question(Pressed(answer, question.id))

    # -------------------------------------------------------------- music
    #
    # The conversation hears a song through the microphone and answers it. While music plays
    # it stays muted (one Haru session, #87) and Velody speaks only through clips (``report``).

    async def music_requested(self) -> None:
        """A song was just sent to the phone: close the conversation before the song starts.
        A song the phone never reports playing gives the conversation back after MUSIC_START_S."""
        await self._sound("music", True, MUSIC_START_S)

    async def music_reported(self, playing: bool) -> None:
        """The phone reports playback every 250 ms while a song plays and once when it stops.
        It also reports a stop between two songs, so the conversation waits MUSIC_GAP_S."""
        await self._sound("music", playing, None if playing else MUSIC_GAP_S)

    async def video_reported(self, playing: bool) -> None:
        """The page reports a video with sound once when it starts and once when it stops."""
        await self._sound("video", playing, None if playing else 0.0)

    async def _sound(self, source: str, playing: bool, ends_after: float | None) -> None:
        ending = self._sound_ends.pop(source, None)
        if ending is not None:
            ending.cancel()
        if playing and source not in self.sounds:
            quiet = not self.sounds
            self.sounds.add(source)
            if quiet:
                log.info("session %s %s playing: conversation muted", self.id, source)
                await self.hold_haru()
        if source in self.sounds and ends_after is not None:
            self._sound_ends[source] = self._spawn(self._sound_ended(source, ends_after))

    async def _sound_ended(self, source: str, delay: float) -> None:
        await asyncio.sleep(delay)
        async with self._speak_lock:  # a clip still being spoken finishes first
            self._sound_ends.pop(source, None)  # from here on a later report must not cancel the reopening
            self.sounds.discard(source)
        if not self.sounds:
            log.info("session %s %s stopped: conversation resumes", self.id, source)
            await self.release_haru()

    def _spawn(self, coro) -> asyncio.Task:
        task = asyncio.create_task(coro)
        self._tasks.append(task)
        task.add_done_callback(lambda t: t in self._tasks and self._tasks.remove(t))
        return task

    async def ack(self, text: str) -> None:
        """Short spoken acknowledgement while the action is still running; pointless once Velody
        is speaking anyway."""
        if self.closed or self._speak_lock.locked():
            return
        resume = self.busy_actions or self.haru is not None
        await self.speak(text, reopen=False)
        if resume:
            await self.release_haru(action_done=False)  # it may have ended without a word meanwhile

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

    async def report(self, speech: str, again: bool = False) -> bool:
        """Make Velody say ``speech`` exactly, then keep the conversation going. False when the phone
        went away before all of it was said.

        Facts go through the workstation TTS (the same voice Haru clones) so
        numbers and names are never paraphrased; a fresh Haru session that
        knows what was just said picks up the follow-up conversation. Sentences she
        has just said are left out, unless the boss asked for them ``again``. When all of it was just
        said, it is said again.
        """
        if self.closed:
            return False
        speech = phrases.spoken(speech)
        if not again and self.deps.clock() - self.said_at < REPEAT_S:
            speech = phrases.not_yet_said(speech, self.said) or speech
        if self.mode == "idle":
            self.mode = "tap"
            self.turn = TurnClock(started=self.deps.clock())
            await self.send_json(msg("mode", mode="tap", reason="report"))
        return await self.speak(speech)

    async def let_haru_finish(self, limit: float = 4.0) -> None:
        """Do not cut Haru mid-sentence: wait for a short pause in its voice."""
        deadline = self.deps.clock() + limit
        while self.haru is not None and self.deps.clock() < deadline:
            if self.deps.clock() - self.assistant_last_voice > HANDOFF_PAUSE:
                return
            await asyncio.sleep(0.05)

    async def let_boss_finish(self, limit: float = 5.0) -> None:
        """Do not start to speak into the boss's sentence."""
        deadline = self.deps.clock() + limit
        while self.vad.active and self.deps.clock() < deadline:
            await asyncio.sleep(0.05)

    async def speak(self, text: str, then_idle: bool = False, reopen: bool = True) -> bool:
        """False when the phone went away before all of ``text`` was said."""
        if self.deps.synthesize is None:
            await self.open_haru(report=text)
            self.watch_remute()
            return not self.closed
        async with self._speak_lock:
            told = await self._speak_locked(text, then_idle)
        if reopen and self.mode != "idle" and not self.busy_actions:
            if self.question_waits():
                await self.rest()
            else:
                await self.open_haru()
        return told

    def watch_remute(self) -> None:
        """One watcher for the latest report Haru speaks itself: an older one would mute this one in its place."""
        if self._remute_task is not None:
            self._remute_task.cancel()
        self._remute_task = self._spawn(self.mute_under_question())

    async def mute_under_question(self, limit: float = 30.0) -> None:
        """A report Haru speaks itself (no synthesis) is heard whatever is asked for. Once it has been said,
        a question that still waits mutes the conversation again."""
        start = self.deps.clock()
        while self.deps.clock() - start < limit:
            if self.assistant_last_voice > start:
                # A pause longer than one between sentences ends the report. Text Haru sends without voice is stray and
                # is not waited for; a voice that begins after such a pause reaches the phone only when the boss said
                # something meanwhile (``heard_from_haru``), and his words start whatever is to follow by themselves.
                if self.deps.clock() - self.assistant_last_voice > ASSISTANT_TURN_GAP:
                    break
            elif self.deps.clock() - start > REPORT_START_S:
                break  # Haru was invited to speak and has not begun: the report is not coming
            await asyncio.sleep(0.1)
        if self.question is not None and self.mode != "idle" and not self.clip_playing and not self.music_playing:
            self.held = True
            self.drain_frames()
            await self.rest()

    async def _speak_locked(self, text: str, then_idle: bool) -> bool:
        pieces = phrases.breaths(text)
        try:
            audio = await self.deps.synthesize(pieces[0])
        except Exception as exc:
            log.warning("tts failed: %s", exc)
            if then_idle:
                self.close_after_speech = True
            await self.open_haru(report=text)
            self.watch_remute()
            return not self.closed
        await self.let_boss_finish()
        await self.let_haru_finish()
        self.drain_frames()
        self.flush_assistant_turn()  # Haru's earlier words are recorded before the clip that answers the boss
        # the live session stays open and muted while the clip plays (#87)
        self.held = True
        self.clip_playing = True
        await self.set_state("speaking")
        await self.send_json(msg("assistant_text", delta=text + " "))
        self.said, self.said_at = text, self.deps.clock()
        self.assistant_recent = (self.assistant_recent + " " + text)[-400:]
        self._cut = False
        played: list[str] = []
        cut = False
        noises = 2
        following = None
        try:
            for piece, after in zip(pieces, [*pieces[1:], None]):
                following = asyncio.create_task(self.deps.synthesize(after)) if after else None
                while (cut := not await self.play_clip(audio)) and noises and await self.was_noise():
                    noises -= 1
                if cut:
                    break
                played.append(piece)
                if following is not None:
                    audio = await following
        except Exception as exc:
            log.warning("tts failed after the first words: %s", exc)
        finally:
            if following is not None:
                following.cancel()
            self.clip_playing = False
        if len(played) < len(pieces):
            self.said = " ".join(played)  # what the boss did not hear may be said again
            if self.closed:
                return False
        await self.rest()
        self.transcript.append(("assistant", text))
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                self.deps.memory.record("assistant", text, self.id)
        if then_idle and not cut:
            await asyncio.sleep(2 * FRAME_SECONDS)  # what was sent ahead is still being played
            await self.set_mode("idle", "stop_phrase")
        # Reopening (when wanted) happens in ``speak`` after the speech lock is released.
        return True

    async def play_clip(self, audio: np.ndarray) -> bool:
        """Send one clip at the pace it is played; False when it was cut short."""
        start = self.deps.clock()
        interruptible = False
        for i in range(math.ceil(len(audio) / FRAME_SAMPLES)):
            interruptible = interruptible or not self.vad.active  # noise that was there before is no interruption
            if interruptible and self.vad.active and i > 3 or self._stopped():
                return False
            chunk = audio[i * FRAME_SAMPLES:(i + 1) * FRAME_SAMPLES]
            await self.send_audio(f32_to_pcm16(np.pad(chunk, (0, FRAME_SAMPLES - len(chunk)))))
            now = self.deps.clock()
            self.turn.assistant_voice(now)
            self.assistant_last_voice = now
            self._voice_marks.append(now)
            ahead = start + (i - 1) * FRAME_SECONDS - self.deps.clock()
            if ahead > 0:
                await asyncio.sleep(ahead)
        return True

    def _stopped(self) -> bool:
        return self._cut or self.closed or self.mode == "idle"

    async def was_noise(self) -> bool:
        """Whether a sound without words cut the clip (a cough, a door, Velody herself): then she goes on
        with what she was saying, or the boss would never hear the rest."""
        cut_at = self.deps.clock()
        await self.let_boss_finish()
        while (self._transcribing or not self.segments.empty()) and not self._stopped():
            await asyncio.sleep(0.05)
        return not self._stopped() and not self.vad.active and self.invited_at < cut_at

    # -------------------------------------------------------------- audio

    async def on_audio(self, data: bytes) -> None:
        now = self.deps.clock()
        self.last_active = time.monotonic()
        self.last_uplink = now
        audio = pcm16_to_f32(data)
        for frame in self.uplink.push(audio):
            level = rms(frame)
            was_active = self.vad.active
            for seg in self.vad.feed(frame):
                self.enqueue_segment(seg)
            if self.vad.active:
                if not was_active:
                    self._voiced_since = now
                    self._sound_frames = self._voiced_frames = 0
                if level > self.vad.threshold():
                    self._voiced_at = now
                    self._sound_frames += int(bool(self.sounds))
                    self._voiced_frames += 1
            if self.vad.active or level > self.vad.threshold():
                self.turn.user_voice(now)
            heard = self.ear.feed(frame)
            if self.haru is not None:
                if self.quiet:
                    heard = [np.zeros_like(frame)]  # muted: the conversation hears true silence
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
            self._early_frame = 0
            return
        self._speech.append(frame)
        self._speech_frames += 1
        if self.deps.is_check is None or self.mode == "idle" or self.early_held or self._transcribing:
            return
        if self._speech_frames - max(self._early_frame, EARLY_FIRST_FRAMES - EARLY_EVERY_FRAMES) < EARLY_EVERY_FRAMES:
            return
        if self._early_task is not None and not self._early_task.done():
            return  # one look-ahead in flight at a time; the next goes out as soon as it is done
        self._early_frame = self._speech_frames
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
        if not text or not self.vad.active or phrases.is_hallucination(text):
            return
        self.side.hears(" ".join([*self._heard, text]), self._voiced_since)
        await self.hold_if_checked(text)

    async def hold_if_checked(self, text: str) -> None:
        """Stop the conversation the moment what the boss is saying needs checking or asks
        something, so it cannot answer first with a guess. In continuous mode the Omni
        conversation stays live; the action runs in the background and steers it."""
        if self.mode == "continuous":
            return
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

    def close_speech(self) -> None:
        """Hand over what the boss said so far as it is."""
        seg = self.vad.flush()
        if seg is not None:
            self.enqueue_segment(seg)

    def enqueue_segment(self, seg: np.ndarray) -> None:
        if self.segments.full():
            self.segments.get_nowait()
            if self._began:
                self._began.popleft()
                self._ended.popleft()
                self._over.popleft()
        self.segments.put_nowait(seg)
        self._began.append(self._voiced_since or self.deps.clock() - len(seg) / SAMPLE_RATE)
        self._ended.append(self._voiced_at or self.deps.clock())
        # Sound over his words makes them not surely his: a second of it, or half of what he said (a video's short
        # last line), whichever is less. A shorter ad over a longer answer does not.
        self._over.append(bool(self.sounds)
                         or self._sound_frames * FRAME_SECONDS >= min(SOUND_MIN_S, self._voiced_frames * FRAME_SECONDS / 2) > 0)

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
            for item in self.heard_from_haru(out, now):
                await self.play_haru(item, now)
            if self.state == "speaking" and not self.clip_playing and now - self.assistant_last_voice > 0.6:
                await self.rest()
            if haru.index >= ROLLOVER_FRAMES and not self.clip_playing and (self.quiet or now - max(self.turn.last_user_voice, self.assistant_last_voice) > 2):
                log.info("session %s rollover at %d frames", self.id, haru.index)
                await self.close_haru()
                if self.mode != "idle":  # the tap turn ended while the old session was closing
                    await self.open_haru()

    def heard_from_haru(self, frame, now: float) -> list:
        """The frames the boss may hear now. Haru answers whatever reaches the microphone, so what
        it says is held back until recognition has found words of the boss's, and dropped when it
        found none (seen 2026-12-22: "완료했어요" and invented weather to an empty room). The boss's
        words give it one turn: left alone it goes on asking the same."""
        if self.quiet:
            return []  # muted while a clip plays or an action checks facts
        voiced = rms(frame.audio) > VOICE_RMS
        if self._hushed:
            self._quiet_frames = 0 if voiced else self._quiet_frames + 1
            self._hushed = self._quiet_frames < 4
            return []
        in_turn = self.haru_speaks(now)
        if in_turn or self.invited_at > self._haru_voice_at and now - self.invited_at < INVITATION_S:
            self._withheld.append(frame)
            frames = self.side.paced(self._withheld, lambda item: rms(item.audio) > VOICE_RMS, begins=not in_turn)
            self._behind += len(frames) - 1
            return frames
        if not voiced and not self._withheld:
            return [frame]
        undecided = self.ear.is_open or self.vad.active or self._transcribing or not self.segments.empty()
        if self.side.undecided and len(self._withheld) < WAIT_FRAMES or undecided and len(self._withheld) < WITHHELD_FRAMES:
            self._withheld.append(frame)
        else:
            self._withheld.clear()
            self._hushed, self._quiet_frames = True, 0
        return []

    def haru_speaks(self, now: float) -> bool:
        return now - self._haru_voice_at < ASSISTANT_TURN_GAP

    def withhold_haru(self) -> None:
        """What she is saying may be no answer to him after all: the rest of it waits until that is known."""
        self.invited_at = self._haru_voice_at = -math.inf

    async def play_haru(self, frame, now: float) -> None:
        voiced = rms(frame.audio) > VOICE_RMS
        if self._behind and not voiced:
            self._behind -= 1  # catch up in the pauses
        else:
            await self.send_audio(f32_to_pcm16(frame.audio))
        if voiced:
            if (not self.aecho and self.vad.active and self._voiced_at and now - self._voiced_at > ECHO_LEAD_S
                    and not self.velody_spoke_around(self._voiced_at)):
                # Without a playback reference: her voice is heard while a segment of his is open (it waits for quiet)
                # and he has stopped. What is voiced from now on is her own voice coming back through the microphone:
                # close his segment at his own last voiced frame, so her echo cannot become "the last thing he said".
                # While he is still talking nothing is cut, and with the reference the phone cancels her voice itself.
                self.close_speech()
            self.turn.assistant_voice(now)
            self.assistant_last_voice = self._haru_voice_at = now
            self._voice_marks.append(now)
            await self.set_state("speaking")
        # Text counts only when Haru is actually speaking (not a clip just before): on silence it can emit phantom words.
        if now - self._haru_voice_at < 0.8:
            words = "".join(self._early_words) + frame.text
            self._early_words.clear()
            if words:
                self.assistant_text += words
                await self.send_json(msg("assistant_text", delta=words))
        else:
            self._early_words.append(frame.text)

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
            if self.assistant_text and now - self.assistant_last_voice > ASSISTANT_TURN_GAP and not self.side.open_words():
                self.flush_assistant_turn()
            if self.mode == "tap" and not self.clip_playing:
                self.turn.busy = self.busy_actions > 0 or self.question is not None  # a waiting question keeps the turn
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
            began = self._began.popleft() if self._began else heard_at
            ended = self._ended.popleft() if self._ended else heard_at
            over = self._over.popleft() if self._over else bool(self.sounds)
            self._transcribing = True
            try:
                text = (await self.deps.transcribe(wav_bytes(seg))).strip()
            except Exception as exc:
                log.warning("stt failed: %s", exc)
                self.invited_at = self.deps.clock()  # without ears of our own, Haru's must do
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
            # Her own voice coming back through the microphone is told by timing alone: she was speaking in the
            # second before he stopped, so what was heard while he "spoke" was her. Judged by when he stopped
            # speaking, not by when recognition finished: words he finished before she replied are his, however
            # long recognition took, and a slow recognition does not let her voice pass as his. A phone with a
            # playback reference cancels it there (``aecho``), and what shares words with her last sentence is never
            # dropped for that (measured 2026-12-22: the text rule caught no echo and dropped 5 real utterances).
            if not self.aecho and self.velody_spoke_around(ended):
                log.info("session %s dropped words heard while Velody speaks: %s", self.id, text)
                continue
            self._heard.append(text)
            self._last_heard = self.deps.clock()
            self._heard_began = min(began, self._heard_began) if self._heard_began and len(self._heard) > 1 else began
            self._heard_over = self._heard_over or over
            # Before anything below can fail: words nobody hands over would be glued to the next utterance.
            if self._merge is None or self._merge.done():
                self._merge = self._spawn(self.merge_heard())
            self.side.hears(" ".join(self._heard), began)  # invites Haru to answer when they are for her
            await self.hold_if_checked(" ".join(self._heard))

    async def merge_heard(self) -> None:
        """Hand what the boss said over as one utterance once he has stopped: a pause in the
        middle of a sentence cuts it into segments, and each piece alone makes a wrong request."""
        while True:
            while (self.vad.active or self._transcribing or not self.segments.empty()
                   or self.deps.clock() - self._last_heard < MERGE_GAP_S):
                await asyncio.sleep(0.1)
            if not self._heard:
                return
            text, began, over = " ".join(self._heard), self._heard_began, self._heard_over
            self._heard.clear()
            self._heard_began, self._heard_over = 0.0, False
            try:
                await self.on_user_text(text, began=began, over_sound=over)
            except Exception:
                log.exception("session %s failed to handle %r", self.id, text[:60])

    def velody_spoke_around(self, ended: float) -> bool:
        """Whether Velody's own voice was heard in the ECHO_TAIL_S before ``ended`` (the moment the boss stopped speaking)."""
        while self._voice_marks and self._voice_marks[0] < ended - 3.0:
            self._voice_marks.popleft()
        return any(ended - ECHO_TAIL_S <= at <= ended + FRAME_SECONDS for at in self._voice_marks)

    async def show_said(self, text: str) -> None:
        """Show the boss's words at once, then swap in the corrected sentence when it is ready."""
        self._said_seq += 1
        self._shown = text
        await self.send_json(msg("user_text", text=text, final=True, seq=self._said_seq))
        if self.deps.polish is not None:
            self._spawn(self.show_polished(text, self._said_seq))

    async def show_polished(self, text: str, seq: int) -> None:
        try:
            polished = (await self.deps.polish(text, list(self.transcript[-6:]))).strip()
        except Exception as exc:
            log.warning("caption correction failed: %s", exc)
            return
        if polished and polished != text and seq == self._said_seq:  # a newer sentence may be on screen
            await self.send_json(msg("user_text", text=polished, final=True, seq=seq))

    async def unshow_said(self, text: str) -> None:
        """Take the caption down again: the words were not for Velody. A newer one stays."""
        if self._shown == text:
            await self.send_json(msg("user_text", text="", final=True, seq=self._said_seq))
            self._said_seq += 1  # a corrected sentence that comes now is not shown

    async def unheard(self, text: str, touched: bool = False) -> None:
        """Words that did not come through the microphone, handled as if the boss had said them. The conversation did
        not hear them, so it is muted and Velody answers. ``touched``: he touched a button the screen's model wrote."""
        if self.mode == "idle":
            self.mode = "tap"
            self.turn = TurnClock(started=self.deps.clock())
            await self.send_json(msg("mode", mode="tap", reason="say"))
        self._cut = True
        self.context["unheard"] = text
        self.busy_actions += 1
        try:
            if touched or self.mode != "continuous":
                await self.hold_haru()
            await self.on_user_text(text, touched, began=self.deps.clock(), over_sound=bool(self.sounds))
        finally:
            self.busy_actions -= 1
        await self.release_haru()

    async def on_user_text(self, text: str, touched: bool = False, began: float | None = None,
                           over_sound: bool = False) -> None:
        """``began``: when he started to say ``text`` (None: unknown, counted as now). ``over_sound``: music or a
        video played on the phone while it was heard, so the microphone may carry that and not him."""
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                text = self.deps.memory.apply_corrections(text)
        if self.deps.match_wake(text) or phrases.called(text):
            self.called_at = self.deps.clock()
        request = text
        show = lambda: self._spawn(self.show_said(text))
        if self.mode == "idle":
            if not (self.wake and self.deps.match_wake(text)):
                return
            # "헤이 슬라임, 날씨 알려줘": wake, then handle what was asked as if said next.
            stripped = self.deps.strip_wake(text)
            request = stripped if stripped is not None else phrases.without_call(text)  # "날씨 알려줘 슬라임"
            await self.show_said(text)
            self.wake_request = request
            await self.set_mode("continuous", "wake")
            self.wake_request = ""
            if not request:
                return
            show = lambda: None
        line = ("user", text)
        self.transcript.append(line)
        self.side.handed_over(request, line, show, lambda: self.keep_said(text, touched),
                              typed=touched or self.context.get("unheard") == text)
        if self.mode == "continuous" and self.deps.match_stop(text):
            if self.deps.on_control is not None:
                await self.deps.on_control(self, {"type": "goodbye"})
            await self.end_question(None)  # a question nobody answers now is over, whatever is said next
            if self.deps.synthesize is not None:
                await self.speak(phrases.another(GOODBYES, self.said), then_idle=True)
            else:
                self.close_after_speech = True
                await self.open_haru(farewell=True)
            return
        if self.question is not None and not touched:
            bare_call = self.deps.strip_wake(text) == "" or (phrases.called(text) and not phrases.without_call(text).strip())
            # What the boss himself says in reply is the answer; whoever asked decides what it means. Words a page
            # wrote for him are not his answer, nor a call of her name alone, nor words he began before the question
            # was asked, nor anything heard while music or a video plays (lyrics, dialogue): only a button answers
            # then. They go on as any other words do.
            if ((began is None or began >= self.question.posted_at) and not bare_call and not over_sound):
                if self.deps.match_stop(text) or phrases.normalize(text) in BARE_STOPS:
                    await self.end_question(None)  # "그만" to a question is not its answer: the question is dropped
                    if self.mode == "tap" and phrases.normalize(text) in BARE_STOPS:
                        return
                else:
                    await self.end_question(text)
                    return
        text = request
        if self.deps.on_user_text is not None:
            # Actions run beside the conversation: hearing keeps transcribing
            # (barge-in, follow-ups) while weather/music/Rex work proceeds.
            self.busy_actions += 1
            if touched:
                self.context.setdefault("touched", []).append(text)
            if over_sound:
                self.context.setdefault("over_sound", []).append(text)  # it may be the song or the video that said it
            self._spawn(self.act(text))
        else:
            self.side.judged(text, "nobody read them")

    def keep_said(self, text: str, touched: bool) -> None:
        if self.deps.memory is None:
            return
        with contextlib.suppress(Exception):
            # What is written on a button is not the boss's own way to put it: nothing is learned about him from it.
            self.deps.memory.record("system" if touched else "user", text, self.id)
        self.user_turns += 1
        if self.user_turns % DISTILL_EVERY == 0:
            asyncio.create_task(self.distill())

    async def act(self, text: str) -> None:
        try:
            await self.deps.on_user_text(self, text)
        except Exception:
            log.exception("session %s action failed", self.id)
            await self.report("앗, 그건 하다가 막혔어요. 한 번만 다시 말씀해 주세요.")
        finally:
            self.busy_actions -= 1
            self.side.judged(text, "done")  # unless the router has told before
        await self.release_haru()

    # ------------------------------------------------------------ control

    async def on_control(self, data: dict) -> None:
        kind = data.get("type")
        self.last_active = time.monotonic()
        if kind == "hello":
            self.device = str(data.get("device") or "")
            self.wake = bool(data.get("wake", True))
            self.aecho = self._aecho_declared = bool(data.get("aecho"))  # what the phone says a conversation would have
            if isinstance(data.get("location"), dict):
                self.location = data["location"]
            if self.deps.on_control is not None:
                await self.deps.on_control(self, data)
            mode = str(data.get("mode") or "idle")
            if mode in ("tap", "continuous") and mode != self.mode:
                await self.set_mode(mode, "hello")
        elif kind == "set_mode":
            mode = str(data.get("mode") or "idle")
            if mode in ("idle", "tap", "continuous"):
                self.ear.set_floor(data.get("mic_noise"))
                if "aecho" in data and self._aecho_declared:  # only until the phone has reported what it really has
                    self.aecho = bool(data["aecho"])
                await self.set_mode(mode, str(data.get("reason") or "phone"))
                if mode == "idle" and self.deps.on_control is not None:
                    await self.deps.on_control(self, {"type": "cancel"})
        elif kind == "location":
            self.location = {k: data.get(k) for k in ("lat", "lon", "accuracy")}
        elif kind == "ping":
            await self.send_json(msg("pong", t=data.get("t")))
        elif kind == "answer":
            await self.on_answer(data)
        elif kind == "aecho":
            # What the phone's conversation audio really has now (its echo canceller attached, or not): this
            # replaces whatever was declared for a conversation.
            self._aecho_declared = False
            self.aecho = bool(data.get("aecho"))
            if "mic" in data:
                log.info("session %s audio: microphone %.20s, sound %.20s, echo cancelled %s", self.id, data["mic"], data.get("output"), self.aecho)
        elif kind == "say":
            if text := str(data.get("text") or "").strip():
                await self.unheard(text, touched=True)
        elif kind == "video":
            await self.video_reported(bool(data.get("playing")))
        elif kind in ("music", "playback", "models", "set_model"):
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
            self.closed = True
            self.last_active = time.monotonic()
            await self.end_question(None)  # nobody is left to answer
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
            await target.unheard(str(data.get("text") or "").strip())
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
            if self.deps.on_start is not None:
                self.deps.on_start()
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
        for_her=side_talk.ask_ear,
    )
    import actions

    installed = actions.install(deps)
    deps.to_stage = installed.stage._send  # the stage's own line: fire and forget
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
