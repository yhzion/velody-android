#!/usr/bin/env python3
"""Velody voice gateway: phone <-> workstation voice bridge with ears and hands.

One WebSocket per phone (see ``protocol.py``). The gateway

- runs its own voice-activity segmentation on the uplink and transcribes each
  utterance with the workstation STT, which drives the wake phrase, the stop
  phrase, memory and the intent router;
- turns intents into actions (``actions.py``) whose results reach the phone's
  screen through the stage server and the boss's ears as spoken clips made by
  the workstation TTS, so facts are never paraphrased.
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

from audio import FRAME_SAMPLES, FRAME_SECONDS, SAMPLE_RATE, FrameAssembler, f32_to_pcm16, pcm16_to_f32
import consent
import handover
import phrases
import speech
import support
from handover import Handed, Said, Sentence, Stretch
import side_talk
import access
from protocol import CONNECTING, FEATURES, GATEWAY_PORT, SERVER_VERSION, TAP_IDLE_SECONDS, Pressed, msg
from side_talk import SideTalk
from spared import spared

log = logging.getLogger("velody.gateway")
_learning: set[asyncio.Task] = set()  # a task nobody holds may vanish while it runs

HOME = Path.home()
STATE_DIR = HOME / ".local/share/velody"
TOKEN_FILE = Path(os.environ.get("VELODY_GATEWAY_TOKEN_FILE") or HOME / ".config/velody/gateway.token")
TAP_NO_SPEECH_SECONDS = 10.0
LET_GO_S = 1.0  # an exchange he opened by holding the screen is over so soon when he lets go without a word
ASSISTANT_TURN_GAP = 1.2
EARLY_HOLD_S = 5.0  # an early stop that no request follows is lifted after this
EARLY_FIRST_FRAMES = 11  # no look-ahead before the boss has spoken 1.5 s
EARLY_EVERY_FRAMES = 9  # then one look-ahead per 1.2 s of speech (#89: one recognition per 3 frames starved the finals)
TALKED_S = 180.0  # after his last words he may go on
MUSIC_GAP_S = 3.0  # between two songs the phone reports a stop; the conversation reopens only after this
MUSIC_START_S = 15.0  # a song sent to the phone that never plays gives the conversation back after this
CALL_WINDOW_S = 15.0  # while music plays, small talk is answered this long after the boss calls Velody by name
GOES_ON_S = 4.0  # in a tap a request that is whole by itself is gone on with no longer than this
MERGE_GAP_S = 0.8  # words that begin sooner than this after the last ones were recognised belong to the same request
TALK_S = 15.0  # an answer waits this long in all for somebody who goes on talking (of the boss's utterances 99% are under 9 s)
THINKS_TIMES = 2  # so often a sound without words ("음", a cough) lets him go on with his sentence for another MERGE_GAP_S
PATIENCE_S = 5.0  # ... and this long for a sound in which no words are recognised
VOICE_RMS = 0.012
DISTILL_EVERY = 6
REPEAT_S = 120.0  # within this time Velody does not say the same sentence again
STEER_S = 90.0  # how long a background fact ("the song is starting") is news for the conversation
GOODBYES = ("네, 이따 또 봬요.", "네, 쉬고 있을게요.")
GREETINGS = ("네, 말씀하세요.", "네, 듣고 있어요.")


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
class Segment:
    """One utterance of the voice detector, on its way to recognition: the first ``size`` frames of ``stretch``."""

    sentence: Sentence
    stretch: Stretch
    size: int
    began: float  # when he started to speak
    ended: float  # his last voiced frame
    over: bool  # music or a video played on the phone meanwhile
    short: bool = False  # too short to be an utterance by itself
    last: bool = True  # nothing more will belong to ``stretch``


@dataclass
class Question:
    """A question with buttons that waits for the boss (#86)."""

    id: str
    text: str
    buttons: list[dict]  # [{"label": str, "answer": str}]
    future: asyncio.Future
    posted_at: float  # only speech that begins after this may answer
    by_word: bool = False  # ``consent.APPROVAL`` presses its first button


QUESTION_TTL_S = 180.0  # a question nobody answers expires quietly
APPROVES_AFTER_S = 1.0  # sooner after a question than this nobody has seen it: the word was meant for the one before
BARE_STOPS = ("그만", "그만해", "그만해요", "그만하세요", "그만해줘", "대화종료")  # to a waiting question: no, and stop
STOPPED = ("네, 하지 않을게요.", "네, 그만둘게요.")  # what he had asked for and has taken back
STOP_WHAT = "앞에 하신 말씀은 아직 하지 않았어요. 그만둘까요, 그대로 할까요?"
SOUND_MIN_S = 1.0  # sound that played this long over his words makes them not surely his; a shorter ad does not
ECHO_LEAD_S = 0.2  # his last voiced frame at least this long ago: he has stopped, and what follows is her echo
GUESTS_IDLE_S = 20.0  # after she has spoken to people who are there, a tapped talk waits so long for one of them
ECHO_TAIL_S = 1.0  # without a playback reference: words that end this close to Velody's own voice are it coming back


# So many frames without a voice end an utterance: 0.67 s, or 0.40 s where it is surely the boss's. The quicker one cuts more
# sentences at a pause (13% of 240 readings of FLEURS, 2% without), so their pieces are recognised together. Read as a whole
# the cut ones have as many wrong characters as uncut (4.5%); read piece by piece and put together, 5.2%.
END_FRAMES, QUICK_FRAMES = 5, 3


class VadSegmenter:
    """Energy VAD over model frames that cuts the uplink into utterances.

    The noise floor adapts on quiet frames. An utterance starts after
    ``start_frames`` voiced frames and ends after ``end_frames`` quiet frames;
    it keeps ``preroll`` frames before the start, because a soft first sound ("ㅎ", "ㅅ")
    fills too little of its frame to count as voiced. With them the longest one is 30 s,
    which is what recognition hears at once. ``flush`` ends an utterance
    when the phone stops sending (its wake gate only sends voiced audio).
    """

    def __init__(self, start_frames: int = 2, end_frames: int = END_FRAMES, preroll: int = 3, min_frames: int = 3, max_frames: int = 222, ratio: float = 3.0, floor: float = 0.004):
        self.start_frames = start_frames
        self.end_frames = end_frames
        self.preroll = preroll
        self.min_frames = min_frames
        self.max_frames = max_frames
        self.ratio = ratio
        self.noise = floor
        self.floor = floor
        self._recent: list[np.ndarray] = []
        self._lead = 0  # how many quiet frames ``speech`` begins with
        self.speech: list[np.ndarray] = []
        self._voiced_run = 0
        self._quiet_run = 0
        self.active = False
        self.tail = 0  # how many quiet frames were at the end of the last one

    def threshold(self) -> float:
        return max(self.noise * self.ratio, self.floor * 2.5)

    @property
    def quiet(self) -> int:
        """How many frames without a voice the utterance ends with so far."""
        return self._quiet_run

    @property
    def begins(self) -> bool:
        """Whether the last frame was voiced or an utterance is open: one more voiced frame opens it."""
        return self._voiced_run > 0

    def feed(self, frame: np.ndarray) -> list[np.ndarray]:
        level = rms(frame)
        voiced = level > self.threshold()
        if not voiced:
            self.noise = 0.95 * self.noise + 0.05 * max(level, self.floor)
        out: list[np.ndarray] = []
        if not self.active:
            self._voiced_run = self._voiced_run + 1 if voiced else 0
            self._recent = [*self._recent, frame][-(self.preroll + self._voiced_run) :]
            if self._voiced_run >= self.start_frames:
                self.active = True
                self.speech = list(self._recent)
                self._lead = len(self.speech) - self._voiced_run
                self._recent = []
                self._quiet_run = 0
            return out
        self.speech.append(frame)
        self._quiet_run = 0 if voiced else self._quiet_run + 1
        if self._quiet_run >= self.end_frames or len(self.speech) - self._lead >= self.max_frames:
            seg = self.flush()
            if seg is not None:
                out.append(seg)
        return out

    def flush(self) -> np.ndarray | None:
        if not self.active:
            return None
        speech = self.speech
        quiet = self.tail = self._quiet_run
        self.speech = []
        self.active = False
        self._voiced_run = 0
        self._quiet_run = 0
        core = speech[: max(0, len(speech) - quiet)]
        if len(core) - self._lead - self.start_frames < self.min_frames:
            return None
        return np.concatenate(core)


class HearingGate:
    """What the conversation is allowed to hear.

    A voice model starts talking by itself when its input carries steady noise (measured: white noise
    at -25 dBFS). The noise floor is the quiet fifth of the last two seconds of input: for
    steady noise that is the noise itself, so the gate shuts and the microphone receives true silence;
    while the boss speaks, the pauses between words keep the floor low and the speech passes.
    Speech opens the gate with a short pre-roll so onsets are not clipped, and a hang time
    keeps it open through the pauses inside a sentence. All durations are in seconds.
    """

    def __init__(self, ratio: float = 2.2, absolute: float = 0.012, floor: float = 0.004, window_s: float = 2.0, open_s: float = 0.12, hang_s: float = 0.8, preroll_s: float = 0.4):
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
            self._recent = [*self._recent, frame][-self.preroll :]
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
    """Decides when an exchange that is not a continuous conversation is over."""

    started: float
    last_user_voice: float = 0.0
    last_assistant_voice: float = 0.0
    user_spoke: bool = False
    assistant_spoke: bool = False
    busy: bool = False
    held: bool | None = None  # he holds the screen to talk, or has let go of it or muted: nobody is heard any more. None: the phone hears him without that
    let_go_at: float = -math.inf
    last_words: float = -math.inf  # when words of his to her were last recognised; looked at only when nobody is heard any more

    def user_voice(self, now: float) -> None:
        self.user_spoke = True
        self.last_user_voice = now

    def assistant_voice(self, now: float) -> None:
        self.assistant_spoke = True
        self.last_assistant_voice = now

    def finished(self, now: float, idle_seconds: float = TAP_IDLE_SECONDS) -> bool:
        if self.busy or self.held:
            return False
        if self.held is False:  # only what he has said counts, and no sound beside it
            if self.last_words > max(self.started, self.last_assistant_voice):
                return now - self.last_words > TAP_NO_SPEECH_SECONDS
            return now - self.let_go_at > LET_GO_S and not (self.assistant_spoke and now - self.last_assistant_voice <= idle_seconds)
        if not self.user_spoke and not self.assistant_spoke:
            return now - self.started > TAP_NO_SPEECH_SECONDS
        if self.user_spoke and not self.assistant_spoke:
            return now - self.last_user_voice > TAP_NO_SPEECH_SECONDS
        last = max(self.last_user_voice, self.last_assistant_voice)
        return now - last > idle_seconds


@dataclass
class Deps:
    """Pluggable collaborators (real ones in ``make_deps``; fakes in tests)."""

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
    singing: Callable[[str, dict], Awaitable[bool]] | None = None  # ... and at whether he sings along where she has asked him to
    overhear: Callable[[bytes, str], Awaitable[str]] | None = None  # recognition for conversation support: with likely words, and private
    recall: Callable[[str, int], Awaitable[list[dict]]] | None = None  # what was said before that may answer a question (``recall.py``)
    support: Callable[["PhoneSession"], Any] | None = None  # conversation support for a phone (``support.Support``)


class PhoneSession:
    def __init__(self, ws, deps: Deps):
        self.ws = ws
        self.deps = deps
        self.id = uuid.uuid4().hex[:12]
        self.mode = "idle"
        self.wake = True
        self.location: dict | None = None
        self.device = ""
        self.segments: asyncio.Queue[Segment] = asyncio.Queue(maxsize=16)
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
        self._waits: asyncio.Task | None = None  # the answer that waits for him to finish, how long it has in all,
        self._waited_s = self._wordless_s = 0.0  # and how long since words of his were recognised
        self.on_clip: Callable[[str, np.ndarray, float], None] | None = None  # told when a piece of what she says begins to sound, and in how many seconds
        self._plays_until = -math.inf  # when the phone will have played the clips it has been sent
        self.user_turns = 0
        self.busy_actions = 0
        self.state = "idle"
        self.context: dict[str, Any] = {}
        self._send_lock = asyncio.Lock()
        self._speak_lock = asyncio.Lock()
        self.held = False
        self.holding = False  # an action asked to hold the conversation (#87)
        self.wake_request = ""
        self.early_held = False
        self._transcribing = False
        self._sentence: Sentence | None = None  # what he is saying, as long as he may still go on with it
        self._turn = asyncio.Lock()  # requests are taken up in the order he said them
        self._taking: set[Handed] = set()  # what he has said that has been handed over, until ``take`` has passed it on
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
        self.words_at = -math.inf  # when words were last recognised, whomever they were for
        self.called_at = -math.inf
        self._sound_ends: dict[str, asyncio.Task] = {}
        self.steering: list[tuple[float, str]] = []
        self.question: Question | None = None
        self._sound_frames = 0  # frames of his segment heard while music or a video played
        self._voiced_frames = 0  # his voiced frames since the utterance began
        self._voice_marks: deque[float] = deque(maxlen=1024)  # two minutes of frames: when Velody's voice was last heard, frame by frame, for as long as an utterance can be
        self._voiced_since = 0.0
        self._voiced_at = 0.0  # the last frame that carried his voice
        self.aecho = False  # the phone cancels Velody's own voice with its playback reference
        self.in_car = False  # ... and she comes out of a car's loudspeakers, of which its microphone hears something all the same
        self.side = SideTalk(self)
        self.said_aside = False  # what she is saying answers side talk
        self._whole_since: tuple[Sentence, float] | None = None  # the sentence in a tap that is a request by now, and since when
        self.speech: speech.Speech | None = None  # she speaks to people who are there (``speech.Speech``): what is heard meanwhile is the room
        self._aecho_declared = False  # ... said so for a conversation in hello; a report of its real state replaces it
        self.support: support.Support | None = None  # made when the phone has said who it is
        self._open_before = False  # whether the conversation was open when she fell silent for conversation support

    @staticmethod
    def _new_vad() -> VadSegmenter:
        return VadSegmenter()

    @property
    def music_playing(self) -> bool:
        return bool(self.sounds)

    # ------------------------------------------------------------- sending

    async def send_json(self, payload: str) -> bool:
        """False when the line was dead already: what must not be lost has to be sent again (``Actions.hand``)."""
        if self.silent and (order := json.loads(payload))["type"] == "music" and (order["action"] == "play" or order["action"] != "stop" and not self.music_playing):
            log.info("session %s keeps quiet: no music in conversation support", self.id)
            return True
        async with self._send_lock:
            try:
                await self.ws.send(payload)
            except ConnectionClosed:
                return False
        return True

    async def send_audio(self, pcm16: bytes) -> None:
        """The one way by which a sound of hers reaches the phone. In conversation support none does, whoever asks for it."""
        if self.silent:
            return
        async with self._send_lock:
            with contextlib.suppress(ConnectionClosed):
                await self.ws.send(pcm16)

    # ----------------------------------- conversation support (``support.py``)

    @property
    def silent(self) -> bool:
        """Whether she only listens, writes down and shows: nothing may sound, he may sit in a meeting."""
        return self.support is not None and self.support.on

    async def goes_silent(self) -> None:
        """Conversation support begins: she breaks off, and the microphone opens for her to listen."""
        self._open_before = self.mode == "continuous"
        if self.speech is not None:
            self.speech.stop("support")
        self.fall_silent()
        self.flush_assistant_turn()
        self._sentence, self.vad = None, self._new_vad()
        await self.end_question(None)
        self.mode, self.turn = "continuous", TurnClock(started=self.deps.clock())
        await self.send_json(msg("mode", mode="continuous", reason="support"))
        await self.set_state("listening")

    async def may_speak(self) -> None:
        """Conversation support is over. The microphone goes back to what it was: whoever still talks in that room is not to be answered aloud."""
        self.vad = self._new_vad()
        if self.mode != "idle" and not self._open_before:
            await self.set_mode("idle", "support")
        elif self.mode != "idle":
            await self.set_state("listening")

    def lyrics_now(self) -> str:
        """The words of the song that plays on the phone, "" when none plays or nobody knows them."""
        if "music" not in self.sounds:
            return ""
        playing = self.context.get("now_playing")
        return " ".join(line["text"] for track in self.context.get("playlist", {}).get("tracks", ()) if track.get("id") == playing for line in track.get("lyrics") or ())

    @staticmethod
    def as_wav(audio: np.ndarray) -> bytes:
        return wav_bytes(audio)

    def busy(self) -> bool:
        """Whether he talks, has just talked, hears something or waits for something: work that can wait gives way (tools/dance/learn.py)."""
        return bool(self.sounds or self.busy_actions) or self.state in ("thinking", "speaking") or self.deps.clock() - self.said_at < TALKED_S or self.support is not None and self.support.busy()

    async def set_state(self, state: str) -> None:
        if state != self.state:
            self.state = state
            await self.send_json(msg("state", state=state))

    async def set_mode(self, mode: str, reason: str, report: str | None = None) -> None:
        if reason == "mute" and not self.silent:
            return await self.mute()
        if self.silent and mode == "tap" and reason != "orb_hold":
            mode = "continuous"  # whoever opens the microphone now opens it for the record
        if reason == "mute":
            mode = "idle"  # nothing of hers is under way that he would hear: the microphone closes at once, and the record rests
        previous, muted = self.mode, self.turn.held is False
        self.mode = mode
        held = self.turn.held = True if reason == "orb_hold" else None
        if self.speech is not None and (mode == "idle" or reason.startswith("orb") and reason != "orb_unmute"):
            self.speech.stop(reason)
        self.side.begins(reason)
        if held and previous != "idle" and self.only_listens:
            self.fall_silent()
        if mode == "idle":
            self.vad = self._new_vad()
            await self.sentence_ends()
            await self.end_question(None)
            await self.set_state("idle")
        elif previous == "idle" or not (self.speech is not None and reason == "orb_unmute"):  # her speech goes on, and listening resumes after it
            self.turn = TurnClock(started=self.deps.clock(), held=held)
            if self.busy_actions:
                await self.hold()  # an answer is on its way; listening resumes after it
            elif reason == "wake" and not self.wake_request and self.deps.synthesize is not None:
                self._spawn(self.speak(phrases.another(GREETINGS, self.said)))
        if mode == "tap" and previous != "tap" and not (muted and previous == "continuous"):
            self.turn = TurnClock(started=self.deps.clock(), held=held)
        await self.send_json(msg("mode", mode=mode, reason=reason))
        log.info("session %s mode %s -> %s (%s)", self.id, previous, mode, reason)
        if self.support is not None:
            if mode == "idle":
                self.support.flush()
            self.support.tell_stage()

    async def mute(self) -> None:
        """He has muted an open conversation. What is under way goes on to its end without his voice, and then ``ticker`` ends it. The mode stays what it was
        here, whatever the phone calls it: his last words are judged and answered as in the conversation he said them in."""
        if self.mode == "idle":  # it has just ended by itself
            self.mode, self.turn = "continuous", TurnClock(started=self.deps.clock())
        self.turn.held = False
        await self.send_json(msg("mode", mode="tap", reason="mute"))
        log.info("session %s muted in mode %s", self.id, self.mode)

    def fall_silent(self) -> None:
        """She stops at once: while she sounds, a phone without the playback reference sends nothing of him."""
        self.stop_clip()
        self.invited_at = -math.inf

    # ---------------------------------------------------------------- context

    def transcript_text(self, max_chars: int = 1200) -> str:
        if self.deps.memory is not None:
            with spared("her memory of the talk"):
                return self.deps.memory.recent_transcript(max_chars)
        lines = [f"{'보스' if role == 'user' else '벨로디'}: {text}" for role, text in self.transcript[-12:]]
        return "\n".join(lines)[-max_chars:]

    def boss_context(self) -> str:
        if self.deps.memory is None:
            return ""
        with spared("her memory of him"):
            return self.deps.memory.card_context(900, topics=False)
        return ""

    def steer(self, text: str) -> None:
        """Remember a background fact for a while, so the next answer carries it as context."""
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
        """Whether the live conversation is muted: nothing she says reaches the phone."""
        return self.held or self.clip_playing

    async def hold(self) -> None:
        """Stop answering while an action checks facts, so she cannot guess them.

        The action lane answers with spoken clips (``ack`` then ``report``) and
        listening resumes when the work is done."""
        self.held = True
        self.holding = True
        self.flush_assistant_turn()
        await self.rest()

    async def rest(self) -> None:
        """What Velody is doing while she does not speak."""
        if self.mode != "idle":
            await self.set_state("thinking" if self.busy_actions or self.early_held else "listening")

    async def release(self, action_done: bool = True) -> None:
        """Resume listening once nothing is being worked on any more. While Velody speaks, whoever
        lets her speak does this afterwards."""
        if not action_done and self.context.get("working"):
            return  # an acknowledgement after a clip: the action that asked for the hold is still registered
        if self.busy_actions:
            return  # an action is still running: it releases the hold when it is done
        self.holding = False
        if self.held and self.mode != "idle" and not self.busy_actions and not self._speak_lock.locked():
            self.held = self.music_playing or self.question_waits()
            if self.question_waits():
                await self.rest()  # the phone must not stay on "thinking" while the question waits for his answer
            else:
                await self.set_state("listening")

    def flush_assistant_turn(self) -> None:
        text = "" if self.said_aside else self.assistant_text.strip()
        self.assistant_text = ""
        if not text:
            return
        self.transcript.append(("assistant", text))
        self.assistant_recent = (self.assistant_recent + " " + text)[-400:]
        if self.deps.memory is not None:
            with spared("keeping what she said"):
                self.deps.memory.record("assistant", text, self.id)

    def addressed(self) -> bool:
        """Whether the boss is talking to Velody: pushed to talk, or called it by name lately."""
        if self.mode == "tap":
            handed = handover.current()
            if self.side.one_request or handed is None or self.side.held(handed.began):  # and not what he said before he muted and held the screen
                return True
        return self.deps.clock() - self.called_at < CALL_WINDOW_S

    def question_waits(self) -> bool:
        """Whether a question (``ask``) still waits for the boss's answer. The conversation stays muted
        so she cannot talk over the question or his yes."""
        return self.question is not None

    # ------------------------------------------- people who are there (#177)

    def has_guests(self) -> bool:
        """Whether she has just spoken to people who are there: what is said to her now may come from one of them, and all of them hear the answer."""
        guests = self.context.get("guests")
        return guests is not None and guests.here()

    async def address(self, talk: speech.Speech) -> None:
        """``talk`` has her voice until it is over. The talk with the boss is closed meanwhile: the boss talk is closed meanwhile."""
        if self.silent:
            return await self.support.tell("대화 지원 중에는 소리 내어 말하지 않아요. 끄고 다시 부탁해 주세요.")
        async with self._speak_lock:
            self.flush_assistant_turn()
            self.speech, self._cut = talk, False
            self.held = self.clip_playing = True
            await self.set_state("speaking")
            try:
                await talk.perform(self)
            finally:
                self.speech, self.clip_playing = None, False
                self.said_at = self.assistant_last_voice = self.deps.clock()
                await self.rest()

    async def play_frame(self, audio: np.ndarray) -> bool:
        """One frame of her voice in a speech, at the pace it is played; no sound of the room cuts it. False once she has been stopped."""
        if self._stopped():
            return False
        await self.send_audio(f32_to_pcm16(audio))
        now = self.deps.clock()
        self._plays_until = max(now, self._plays_until) + FRAME_SECONDS
        if rms(audio) > VOICE_RMS:
            if not self.aecho and self.vad.active and self._voiced_at and now - self._voiced_at > 0.6 and not self.velody_spoke_around(self._voiced_at):
                # Without a playback reference, her voice is heard while a segment of his is open:
                # close his segment at his own last voiced frame, so her echo cannot become "the last thing he said".
                self.close_speech()
            self.turn.assistant_voice(now)
        if (ahead := self._plays_until - 2 * FRAME_SECONDS - now) > 0:
            await asyncio.sleep(ahead)
        return not self._stopped()

    # --------------------------------------------------------- questions

    async def ask(self, text: str, buttons: list[dict], ttl_s: float = QUESTION_TTL_S, by_word: bool = False) -> str | None:
        """Put a question with buttons to the boss and wait for his answer (#86).

        The question is shown on the phone and on the stage; the session is held meanwhile, so nothing is asked again by voice. Resolves with the ``answer`` of the button he
        touched, as ``Pressed``, or with what he said in reply, or None when the question expires, is stopped, the
        conversation goes idle, the phone drops or a newer question replaces it. ``by_word``: saying
        ``consent.APPROVAL`` is a touch of the first button, and the screens say so."""
        if self.closed or self.mode == "idle":
            return None
        buttons = [{"label": str(b.get("label") or b.get("answer") or "").strip(), "answer": str(b.get("answer") or "").strip()} for b in buttons if str(b.get("answer") or "").strip()]
        question = Question(uuid.uuid4().hex[:12], text, buttons, asyncio.get_running_loop().create_future(), self.deps.clock(), by_word and bool(buttons))
        # The new question takes the place of the old one before anything is awaited: nothing may end up waiting
        # that nobody holds (an older ``end_question`` still sending its ``done`` would otherwise overwrite it).
        older, self.question = self.question, question
        self._spawn(self._question_expires(question.id, ttl_s))
        log.info("session %s asks something of %d characters with %d buttons", self.id, len(text), len(buttons))
        try:
            if older is not None:
                await self.end_question(None, older)
            if self.question is not question:
                return question.future.result()  # ended while an older one was put down: nothing of it is shown
            shown = text
            if question.by_word and not (self.music_playing or self.has_guests()):  # else the word does not count
                shown += f"\n“{consent.APPROVAL}”이라고 말해도 ‘{buttons[0]['label']}’ 버튼이 눌려요."
            await self.send_json(msg("question", id=question.id, text=shown, buttons=buttons))
            self._to_stage({"type": "question", "device": self.device, "id": question.id, "text": shown, "buttons": buttons, "ttl_s": ttl_s})
            if self.closed or self.mode == "idle":  # the phone or the conversation went meanwhile
                await self.end_question(None)
                return None
            await self.hold()
            return await question.future
        except asyncio.CancelledError:
            await self.end_question(None, question)  # whoever asked is gone: its own question must not stay up
            raise

    def _to_stage(self, message: dict) -> None:
        if self.deps.to_stage is not None:
            with spared("a word to the stage"):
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
            await self.release()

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
    # it stays muted (one conversation, #87) and Velody speaks only through clips (``report``).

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
                await self.hold()
        if source in self.sounds and ends_after is not None:
            self._sound_ends[source] = self._spawn(self._sound_ended(source, ends_after))

    async def _sound_ended(self, source: str, delay: float) -> None:
        await asyncio.sleep(delay)
        async with self._speak_lock:  # a clip still being spoken finishes first
            self._sound_ends.pop(source, None)  # from here on a later report must not cancel the reopening
            self.sounds.discard(source)
        if not self.sounds:
            log.info("session %s %s stopped: conversation resumes", self.id, source)
            await self.release()

    def _spawn(self, coro) -> asyncio.Task:
        task = asyncio.create_task(coro)
        self._tasks.append(task)
        task.add_done_callback(lambda t: t in self._tasks and self._tasks.remove(t))
        return task

    async def ack(self, text: str) -> None:
        """Short spoken acknowledgement while the action is still running; pointless once Velody
        is speaking anyway."""
        if self.closed or self.silent or self._speak_lock.locked():
            return
        resume = self.busy_actions
        await self.speak(text, reopen=False)
        if resume:
            await self.release(action_done=False)  # it may have ended without a word meanwhile

    async def distill(self) -> None:
        try:
            result = await asyncio.to_thread(self.deps.memory.distill)
            log.info("session %s distilled memory: %s", self.id, result)
        except Exception as exc:
            log.warning("distill failed: %s", exc)

    async def report(self, speech: str, again: bool = False, passing: bool = False) -> bool:
        """Make Velody say ``speech`` exactly, then keep the conversation going. False when the phone
        went away before all of it was said.

        Facts go through the workstation TTS so
        numbers and names are never paraphrased. Sentences she
        has just said are left out, unless the boss asked for them ``again``. When all of it was just
        said, it is said again. ``passing``: a word on the way (``navigation``), after which a muted
        conversation is muted again.
        """
        if self.closed:
            return False
        if self.silent:
            await self.support.tell(speech)
            return True
        speech = phrases.spoken(speech)
        if not again and self.deps.clock() - self.said_at < REPEAT_S:
            speech = phrases.not_yet_said(speech, self.said) or speech
        muted = self.mode == "idle"
        if muted:
            self.mode = "tap"
            self.turn = TurnClock(started=self.deps.clock())
            await self.send_json(msg("mode", mode="tap", reason="report"))
        back = passing and muted and not self.question_waits()  # a question keeps the conversation, and would end with it
        return await self.speak(speech, then_idle=back, reopen=not back)

    def boss_goes_on(self) -> bool:
        """Whether he is speaking, is just beginning to, or has spoken and it is not known yet what."""
        begins = self.vad.begins and self.deps.clock() - self.last_uplink < 3 * FRAME_SECONDS
        return self.vad.active or begins or self._transcribing or not self.segments.empty()

    def unsettled(self, but: Handed | None = None) -> bool:
        """Whether he may still go on with words of his, other than the request ``but``."""
        sentence = self._sentence
        return sentence is not None and (sentence.fresh or sentence.handed is not None and sentence.handed is not but)

    def words_on_their_way(self) -> bool:
        """Whether something he has said may still reach the question that waits: it is being recognised or put together, or it has been handed over
        and not passed on. What she began to read meanwhile it would cut short, and an order counts as read when she has begun it twice."""
        sentence = self._sentence
        if self._transcribing or not self.segments.empty() or sentence is not None and sentence.fresh:
            return True
        return any(handed is not handover.current() and not handed.whole.cancelled() for handed in self._taking)

    @property
    def only_listens(self) -> bool:
        """He holds the screen of a phone without the playback reference, or in his car. It cannot tell her voice from his, so what he says over hers would be
        dropped as her echo: she keeps silent until he has let go."""
        return bool(self.turn.held) and (not self.aecho or self.in_car)

    async def let_boss_finish(self, unless_words_since: float = math.inf) -> None:
        """Do not start to speak into the boss's sentence, nor between two halves of it: only what answers the first half
        may come before the second. Noise opens the voice detector as well, a television talks on and a song never ends:
        one answer, whatever the number of its pieces, waits for them ``PATIENCE_S`` or ``TALK_S`` in all. A voice that reads a question also waits for
        what may answer it (``handover.held_back``), whoever else talks."""
        if not self.aecho:
            await handover.sentence_over()  # on this phone a short second half would be taken for the echo of her answer
        if (answer := asyncio.current_task()) is not self._waits:
            self._waits, self._waited_s, self._wordless_s = answer, 0.0, 0.0
        owner, holds = handover.held_back.get() or (None, None)
        held = holds if owner is answer else None  # not what a task inherits that was started while she read
        then = self.deps.clock()
        while (self.only_listens or self.boss_goes_on() or self.unsettled(but=handover.current())) and not self.side.others_talk or held is not None and held():
            if handover.withdrawn():
                raise asyncio.CancelledError  # this answers a half sentence, and must not hold up the answer to the whole
            if self.closed or not self.only_listens and self.out_of_patience() or self.invited_at >= unless_words_since:
                return
            await asyncio.sleep(0.05)
            now = self.deps.clock()
            if self.only_listens:
                then = now  # he says himself when he is done: that uses up no patience
                continue
            self._waited_s += now - then
            # An early hold has recognised words in what he is saying, and there is no look-ahead after it.
            words = self.words_at > then or self.early_held and self.vad.active
            self._wordless_s = 0.0 if words and not self.music_playing else self._wordless_s + now - then
            then = now

    def out_of_patience(self) -> bool:
        return self._waited_s > TALK_S or self._wordless_s > PATIENCE_S

    def words_begin(self, text: str) -> Said:
        said = Said(text)
        if (handed := handover.current()) is not None:
            handed.speaks(said)
            if self._sentence is not None and self._sentence.handed is handed:
                self._sentence.answered()
        return said

    async def speak(self, text: str, then_idle: bool = False, reopen: bool = True) -> bool:
        """False when the phone went away before all of ``text`` was said."""
        if self.silent:
            await self.support.tell(text)
            if then_idle:
                await self.set_mode("idle", "stop_phrase")
            return True
        if self.deps.synthesize is None:
            await self.let_boss_finish()
            self.words_begin(text).give()
            await self.send_json(msg("assistant_text", delta=text + " "))
            self.transcript.append(("assistant", text))
            return not self.closed
        async with self._speak_lock:
            told = await self._speak_locked(text, then_idle)
        if reopen and self.mode != "idle" and not self.busy_actions:
            if self.question_waits():
                await self.rest()
            else:
                await self.release()
        return told

    async def _speak_locked(self, text: str, then_idle: bool) -> bool:
        pieces = phrases.breaths(text)
        try:
            audio = await self.deps.synthesize(pieces[0])
        except Exception as exc:
            log.warning("tts failed: %s", exc)
            if then_idle:
                self.close_after_speech = True
            await self.let_boss_finish()
            self.words_begin(text).give()
            await self.send_json(msg("assistant_text", delta=text + " "))
            self.transcript.append(("assistant", text))
            if then_idle:
                await self.set_mode("idle", "stop_phrase")
            else:
                await self.rest()
            return not self.closed
        await self.let_boss_finish()
        await self.let_boss_finish()  # last: from here to the first sound nothing is waited for
        said = self.words_begin(text)
        self.flush_assistant_turn()  # what she said before the clip that answers the boss is recorded first
        line = ("assistant", said)
        self.transcript.append(line)  # at once: what he says into it must find it there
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
                said.piece = piece
                while (cut := not await self.play_clip(audio, said)) and noises and await self.was_noise():
                    noises -= 1
                if cut:
                    break
                played.append(piece)
                said.before, said.piece = " ".join(played), ""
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
                self.transcript[:] = [other for other in self.transcript if other is not line]
                return False
        else:
            said.give()
        await self.rest()
        if self.deps.memory is not None:
            with spared("keeping what she said"):
                self.deps.memory.record("assistant", text, self.id)
        if then_idle and not cut:
            await asyncio.sleep(2 * FRAME_SECONDS)  # what was sent ahead is still being played
            await self.set_mode("idle", "stop_phrase")
        # Reopening (when wanted) happens in ``speak`` after the speech lock is released.
        return True

    def stop_clip(self) -> None:
        self._cut = True

    async def play_clip(self, audio: np.ndarray, said: Said) -> bool:
        """Send one piece of ``said`` at the pace it is played; False when it was cut short."""
        now = self.deps.clock()
        start = max(now, self._plays_until)
        if self.on_clip is not None:
            self.on_clip(said.piece, audio, start - now)
        interruptible = False
        # She speaks into a sound that does not end, into the talk of others, or gives a lesson he follows by touch: words for her cut her short, a sound does not.
        noisy = self.out_of_patience() or self.side.others_talk or self.on_clip is not None
        for i in range(math.ceil(len(audio) / FRAME_SAMPLES)):
            interruptible = interruptible or not self.vad.active  # noise that was there before is no interruption
            if noisy and self.side.told_at > start:
                self._cut = True
            if interruptible and self.vad.active and i > 3 and not noisy or self._stopped():
                return False
            chunk = audio[i * FRAME_SAMPLES : (i + 1) * FRAME_SAMPLES]
            await self.send_audio(f32_to_pcm16(np.pad(chunk, (0, FRAME_SAMPLES - len(chunk)))))
            said.share = min(1.0, (i + 1) * FRAME_SAMPLES / len(audio))
            now = self.deps.clock()
            self._plays_until = start + (i + 1) * FRAME_SECONDS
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
        await self.let_boss_finish(unless_words_since=cut_at)  # his words are answered next: nothing of this holds that up
        while (self._transcribing or not self.segments.empty() or self.side.weighing) and not self._stopped() and self.side.told_at < cut_at:
            await asyncio.sleep(0.05)
        ended = not self.vad.active or self.out_of_patience() or self.side.others_talk  # or it goes on without a word in it
        return not self._stopped() and ended and self.side.told_at < cut_at

    # -------------------------------------------------------------- audio

    async def on_audio(self, data: bytes) -> None:
        now = self.deps.clock()
        self.last_active = time.monotonic()
        self.last_uplink = now
        audio = pcm16_to_f32(data)
        for frame in self.uplink.push(audio):
            if self.silent:
                self.support.listen(frame, held=bool(self.turn.held))
                continue
            level = rms(frame)
            was_active = self.vad.active
            if self._sentence is not None and self._sentence.current is not None:
                self._sentence.current.frames.append(frame)
            cut = self.vad.feed(frame)
            if was_active and not self.vad.active:
                self.piece_ends(cut[0] if cut else None)
            if self.vad.active:
                if not was_active:
                    self.piece_begins()
                    self._voiced_since = now
                    self._sound_frames = self._voiced_frames = 0
                if level > self.vad.threshold():
                    self._voiced_at = now
                    self._sound_frames += int(bool(self.sounds))
                    self._voiced_frames += 1
            if (self.vad.active or level > self.vad.threshold()) and self.side.counts(self.began(self._voiced_since if self.vad.active else now)):
                self.turn.user_voice(now)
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
        if self.comes_and_goes_with_her(self._voiced_since, self.deps.clock()):
            return  # it may be she; when it goes on after her, the next look tells
        try:
            text = (await self.deps.transcribe(wav_bytes(audio))).strip()
        except Exception as exc:
            log.debug("early check failed: %s", exc)
            return
        if self.speech is not None:
            self.speech.hears(text)  # applause does not end, and "그만" in it counts
            return
        if not text or not self.vad.active or phrases.is_hallucination(text) or self.side.to_sing(self._voiced_since):
            return  # while he is asked to sing only the whole of what he says can tell
        self.words_at = self.deps.clock()
        sentence = self._sentence
        self.side.hears(" ".join(filter(None, (sentence and sentence.text, text))), self.began(self._voiced_since))
        await self.hold_if_checked(text)

    async def hold_if_checked(self, text: str) -> None:
        """Stop answering the moment what the boss is saying needs checking or asks
        something, so she cannot answer first with a guess."""
        to_people = speech.likely(text)  # they are to hear her first word, and not the one with which she would have answered him
        if self.mode == "continuous" and not to_people or self.mode == "idle" or self.early_held:
            return
        if self.mode == "tap" and not self.side.turned_to_her():
            return  # talk in the room
        if not to_people and (self.deps.is_check is None or not self.deps.is_check(text)):
            return
        log.info("session %s early hold on %r", self.id, text[:60])
        self.early_held = True
        await self.hold()
        self._spawn(self.early_watchdog())

    async def early_watchdog(self) -> None:
        await asyncio.sleep(EARLY_HOLD_S)
        if self.early_held:
            self.early_held = False
            await self.release()

    @property
    def utterance_began(self) -> float:
        return self._voiced_since

    def began(self, piece: float) -> float:
        """When the sentence began that goes on with the utterance that began at ``piece``. Once she has begun to answer it, what he adds stands alone."""
        sentence = self._sentence
        if sentence is None or not sentence.open or sentence.handed is not None and sentence.handed.said:
            return piece
        return piece if self.side.held(piece) and not self.side.held(sentence.began) else sentence.began  # begun before he muted

    def piece_begins(self) -> None:
        """He starts to speak: a new sentence, or more of the one he may still go on with."""
        sentence = self.open_sentence()
        if not sentence.open:  # and it stays so to the end of the sentence
            # A wake call, a song and, without the playback reference, her own voice are left the longer pause.
            sentence.quick = self.aecho and not self.sounds and self.answers_at_once()
            if not sentence.quick:
                sentence.current = None
        self.vad.end_frames = QUICK_FRAMES if sentence.quick else END_FRAMES
        if sentence.quick and sentence.current is None:
            sentence.current = Stretch(list(self.vad.speech))
            sentence.stretches.append(sentence.current)

    def piece_ends(self, audio: np.ndarray | None) -> None:
        """He pauses, or has finished. ``audio``: what he has just said; None when it is too short to be an utterance."""
        sentence = self._sentence
        if sentence is None:
            return
        if (stretch := sentence.current) is None:
            if audio is not None:
                self.enqueue_segment(audio)
            return
        size = len(stretch.frames) - self.vad.tail
        last = len(stretch.frames) - stretch.skip >= self.vad.max_frames  # 30 s: what follows is recognised by itself
        if last:
            sentence.current = None
        self.recognise(sentence, stretch, size, short=audio is None, last=last)

    def close_speech(self) -> None:
        """Hand over what the boss said so far as it is."""
        if self.vad.active:
            self.piece_ends(self.vad.flush())

    def open_sentence(self) -> Sentence:
        if self._sentence is None:
            self._sentence = Sentence(heard_at=self.deps.clock())
            self._spawn(self.follow(self._sentence))
        return self._sentence

    def enqueue_segment(self, audio: np.ndarray) -> None:
        """An utterance that is recognised by itself."""
        sentence, stretch = self.open_sentence(), Stretch([audio])
        sentence.stretches.append(stretch)
        self.recognise(sentence, stretch, 1)

    def recognise(self, sentence: Sentence, stretch: Stretch, size: int, short: bool = False, last: bool = True) -> None:
        if self.segments.full():
            self.segments.get_nowait()
        now = self.deps.clock()
        # Sound over his words makes them not surely his: a second of it, or half of what he said (a video's short
        # last line), whichever is less. A shorter ad over a longer answer does not.
        over = self._sound_frames * FRAME_SECONDS >= min(SOUND_MIN_S, self._voiced_frames * FRAME_SECONDS / 2) > 0
        seconds = sum(map(len, stretch.frames[stretch.skip : size])) / SAMPLE_RATE
        self.segments.put_nowait(Segment(sentence, stretch, size, began=self._voiced_since or now - seconds, ended=self._voiced_at or now, over=bool(self.sounds) or over, short=short, last=last))

    async def ticker(self) -> None:
        while True:
            await asyncio.sleep(0.25)
            now = self.deps.clock()
            if now - self.last_uplink > 0.6:
                self.close_speech()
                if self.silent:
                    self.support.flush()
            if self.assistant_text and now - self.assistant_last_voice > ASSISTANT_TURN_GAP and not self.side.open_words():
                self.flush_assistant_turn()
            if (self.mode == "tap" or self.turn.held is False) and not self.clip_playing and self.exchange_over(now):
                await self.set_mode("idle", "turn_end")
            if self.close_after_speech and self.mode != "idle" and self.turn.assistant_spoke and now - self.assistant_last_voice > 1.5:
                self.close_after_speech = False
                await self.set_mode("idle", "stop_phrase")

    def exchange_over(self, now: float) -> bool:
        """Whether an exchange that is not a continuous conversation has come to its end."""
        turn = self.turn
        turn.busy = self.busy_actions > 0 or self.question is not None  # a waiting question keeps the turn
        if turn.held is False:
            # What he has said is still being recognised, or put together; or she has something to say that does not sound yet.
            turn.busy = turn.busy or self.boss_goes_on() or self._sentence is not None or self._speak_lock.locked()
            turn.last_words = self.side.last_words()
            return turn.finished(now, TAP_IDLE_SECONDS)  # and no guest is heard either
        idle = GUESTS_IDLE_S if self.has_guests() else TAP_IDLE_SECONDS
        return turn.finished(now, idle) and not self.side.holds(max(turn.last_user_voice, turn.last_assistant_voice) + idle)

    # ----------------------------------------------------------- hearing

    async def hearing(self) -> None:
        while True:
            seg = await self.segments.get()
            sentence, stretch = seg.sentence, seg.stretch
            if sentence is not self._sentence:
                continue  # he has taken it back
            heard_at = self.deps.clock()
            if self.comes_and_goes_with_her(seg.began, seg.ended) and not await self.speaks_to_her(seg):
                if not sentence.open:
                    sentence.heard_at = self.deps.clock()
                self.still_thinks(sentence)
                continue
            audio = np.concatenate(stretch.frames[stretch.skip : seg.size])
            if seg.last:
                stretch.frames = []
            self._transcribing = True
            try:
                text = (await self.deps.transcribe(wav_bytes(audio))).strip()
            except Exception as exc:
                log.warning("stt failed: %s", exc)
                self.invited_at = self.deps.clock()
                continue
            finally:
                self._transcribing = False
                stretch.read = seg.size
                if not sentence.open:
                    sentence.heard_at = self.deps.clock()  # a sound that he may still go on from
            if sentence is not self._sentence:
                continue  # and so he has while it was recognised
            if sentence.open:
                text = phrases.without_fillers(text)
            if not text:
                self.still_thinks(sentence)
                continue
            seconds = len(audio) / SAMPLE_RATE
            log.info("session %s heard %.1fs in %.2fs: %r", self.id, seconds, self.deps.clock() - heard_at, text[:80])
            if phrases.is_hallucination(text):
                log.info("session %s dropped a speech recognition phantom: %r", self.id, text)
                self.still_thinks(sentence)
                continue
            if self.speech is not None and not self.speech.hears(text, whole=True):
                continue  # laughter, applause and talk in the room ask for nothing
            # Her own voice coming back through the microphone is told by timing alone: she was speaking in the
            # second before he stopped, so what was heard while he "spoke" was her. Judged by when he stopped
            # speaking, not by when recognition finished: words he finished before she replied are his, however
            # long recognition took, and a slow recognition does not let her voice pass as his. A phone with a
            # playback reference cancels it there (``aecho``), and what shares words with her last sentence is never
            # dropped for that (measured 2026-12-22: the text rule caught no echo and dropped 5 real utterances).
            if not self.aecho and self.velody_spoke_around(seg.ended):
                log.info("session %s dropped words heard while Velody speaks: %s", self.id, text)
                continue
            if await self.side.sings(text, seg.began):
                continue
            if seg.short and not sentence.open and phrases.normalize(text) not in phrases.ALONE:
                log.info("session %s dropped a short sound taken for %r", self.id, text)
                continue
            was_open, before, was_fresh = sentence.open, sentence.text, sentence.fresh
            stretch.text = text
            if phrases.normalize(sentence.text) == phrases.normalize(before):
                self.still_thinks(sentence)
                continue
            kind = words = ""
            if was_open:
                said = before or sentence.handed.all_words
                # A reply to a question is a sentence by itself, and so is a stop word.
                whole = self.question is not None or phrases.normalize(said) in phrases.CANCELS or phrases.complete(said)
                kind, words = self.closing(sentence.text, before) if whole is not False else ("", "")
            if kind == "cancel":
                log.info("session %s stopped: %s", self.id, said[:60])
                sentence.stop(stretch, seg.size, words, phrases.another(STOPPED, self.said) if whole else STOP_WHAT)
            if kind == "farewell":
                sentence.closes(stretch, seg.size, before, words)
            else:
                sentence.farewell = None
            if not kind and (stop := sentence.stop_word) is not None and phrases.complete(text) and not phrases.leans(text):
                stop.text, sentence.stop_word = "", None  # it has done its work, and what he says now stands alone
            if not was_open or kind == "cancel":
                sentence.began, sentence.over_sound = seg.began, False
            sentence.over_sound = sentence.over_sound or seg.over
            sentence.fresh = was_fresh or kind != "farewell"
            sentence.heard_at, sentence.waited = self.deps.clock(), 0
            self.words_at = self.deps.clock()
            self.side.hears(" ".join(filter(None, (sentence.text, words if kind == "farewell" else ""))), self.began(seg.began))
            await self.hold_if_checked(sentence.text)
            self.advance(sentence)

    def still_thinks(self, sentence: Sentence) -> None:
        """A sound without words after what he has said: he may be looking for the rest of it. With a pause of 0.7 to 1.0 s on
        either side of an "음" half an order went out in 24 of 60 sentences. Coughs do not hold an order up for ever."""
        if sentence.open and sentence.waited < THINKS_TIMES:
            sentence.waited += 1
            sentence.heard_at = self.deps.clock()

    def answers_at_once(self) -> bool:
        """Whether his words are for Velody whatever they are: he tapped, or a conversation is open. While music plays
        in one, what is heard may be the song."""
        return self.mode == "tap" or self.mode == "continuous" and (not self.music_playing or self.addressed())

    async def follow(self, sentence: Sentence) -> None:
        while self._sentence is sentence:
            left = sentence.heard_at + self.window(sentence) - self.deps.clock()
            await asyncio.sleep(left if 0 < left < 0.05 else 0.05)
            self.advance(sentence)

    @staticmethod
    def window(sentence: Sentence) -> float:
        """He may go on with it so long after its last words were recognised. What is found out sooner by the quicker detector is
        waited for longer: he may pause as long as ever."""
        return MERGE_GAP_S + (END_FRAMES - QUICK_FRAMES) * FRAME_SECONDS * sentence.quick

    def advance(self, sentence: Sentence) -> None:
        """Hand over what the boss said. A pause in the middle of a sentence cuts it into pieces, and each piece alone makes a
        wrong request: words that are not surely for Velody wait until he has stopped for ``MERGE_GAP_S``. Those that are go
        out at once, and until then the request may be taken back (``handover``)."""
        if self._sentence is not sentence:
            return
        if (
            self.side.one_request
            and self._whole_since is not None
            and self._whole_since[0] is sentence
            and self.deps.clock() - self._whole_since[1] > GOES_ON_S
            and not (sentence.fresh or self._transcribing or not self.segments.empty())
        ):
            sentence.handed.settle()  # people go on talking, and he would never be answered: what is being said now stands alone
            self._sentence = None
            if self.vad.active:
                self.piece_begins()
            return
        if self.boss_goes_on():
            return
        over = self.deps.clock() - sentence.heard_at >= self.window(sentence)
        if over:
            self._sentence = None
        if sentence.fresh and (over or self.answers_at_once()):
            self.hand_over(sentence)
        if over and (request := sentence.handed) is not None:
            request.settle()
            if sentence.farewell is not None:
                bye = Handed(sentence.farewell.text, sentence.heard_at, sentence.over_sound)
                bye.settle()
                self.busy_actions += 1
                self._spawn(self.take(bye, request))

    def hand_over(self, sentence: Sentence) -> None:
        """Hand the words of ``sentence`` over, in the place of the request that was made of its beginning."""
        text, earlier, stopped, reply = sentence.text, sentence.handed, sentence.stopped, sentence.reply
        sentence.fresh, sentence.stopped, sentence.reply = False, False, ""
        if self.assistant_text and self.assistant_last_voice < sentence.heard_at:
            self.flush_assistant_turn()  # what she said before he spoke comes before his words
        if earlier is None or stopped:
            seq = earlier.seq if earlier is not None and not earlier.said else None
            only_stops = phrases.normalize(text) in phrases.CANCELS and self.question is None
            handed = Handed(text, sentence.began, sentence.over_sound, sentence, seq=seq, reply=reply if only_stops else "")
        else:
            handed = earlier.goes_on(text, sentence.over_sound)
        if earlier is not None:
            log.info("session %s goes on with %r: %s", self.id, earlier.text[:60], "stopped" if stopped else "answered already" if earlier.said else "taken back")
            self.busy_actions += 1  # until ``take`` ends: the conversation is not given back between the two
            self.take_back(earlier)
        sentence.handed = handed
        if (self._whole_since is None or self._whole_since[0] is not sentence) and phrases.complete(text):
            self._whole_since = sentence, self.deps.clock()
        self._taking.add(handed)
        self._spawn(self.take(handed, earlier))

    def closing(self, text: str, before: str) -> tuple[str, str]:
        """What ``text`` ends with after ``before``, the part of it he had said already (it may be spelled a little differently
        now): ("cancel", "그만"), ("farewell", "잘자"), or two empty strings when he has said anything else."""
        words, said = phrases.without_call(text).split(), len(phrases.normalize(before))
        for n in reversed(range(len(words))):
            if abs(len(phrases.normalize(" ".join(words[:n]))) - said) <= said // 6 + bool(said):
                rest = " ".join(words[n:])
                if phrases.normalize(rest) in phrases.CANCELS:
                    return "cancel", rest
                if self.deps.match_stop(rest) or phrases.normalize(rest) in BARE_STOPS:
                    return "farewell", rest
        return "", ""

    def take_back(self, handed: Handed) -> None:
        """Nothing more is done for ``handed``. Unless she has begun to answer it, no trace of it is left."""
        handed.withdraw()
        if handed.line is not None:
            self.side.taken_back(handed.line, answered=bool(handed.said))
        if not handed.said:
            self.transcript[:] = [line for line in self.transcript if line is not handed.line]

    async def take(self, handed: Handed, earlier: Handed | None) -> None:
        """Handle one request, once nothing works for the one it replaces any more, and after the ones he said before."""
        try:
            handed.enter()
            if earlier is not None:
                await earlier.gone()
            async with self._turn:
                if handed.reply:
                    await self.tell_stopped(handed)
                else:
                    await self.on_user_text(handed.text, began=handed.began, over_sound=handed.over_sound)
        except Exception:
            log.exception("session %s failed to handle %r", self.id, handed.text[:60])
        finally:
            self._taking.discard(handed)
            if earlier is not None:
                await self.work_ends()

    async def tell_stopped(self, handed: Handed) -> None:
        """What he had asked for is not done: he hears that, and the conversation keeps it."""
        handed.words = handed.text
        await self.show_said(handed.text, handed)
        await handover.sentence_over()
        self.early_held = False
        self.transcript.append(("user", handed.text))
        self.keep_said(handed.text, False)
        await self.report(handed.reply)

    async def sentence_ends(self, line_lost: bool = False) -> None:
        """He cannot go on. When he has left himself, what he has just said is cancelled with the conversation. When the
        line has dropped, a request he had finished is still carried out, and half of one is not."""
        sentence, self._sentence = self._sentence, None  # what is still being recognised of it belongs to nobody
        if sentence is None:
            return
        if (handed := sentence.handed) is None:
            return
        if line_lost and not self.boss_goes_on() and not sentence.fresh:
            handed.settle()
            return
        self.take_back(handed)
        await handed.gone()

    def velody_spoke_around(self, ended: float) -> bool:
        """Whether Velody's own voice was heard in the ECHO_TAIL_S before ``ended`` (the moment the boss stopped speaking)."""
        while self._voice_marks and self._voice_marks[0] < ended - 32.0:
            self._voice_marks.popleft()
        return any(ended - ECHO_TAIL_S <= at <= ended + FRAME_SECONDS for at in self._voice_marks)

    # In his car her voice comes out of the loudspeakers and goes back in through the microphone, and what the canceller leaves of it was taken
    # for his words on 2026-12-24. A sound cuts her short (``play_clip``): he goes on then, and what comes back of her ends with her.

    def comes_and_goes_with_her(self, began: float, ended: float) -> bool:
        """Whether an utterance began while she could be heard in his car, and was over when she was. While he holds the screen she is silent and all of it is his."""
        return self.in_car and self.speech is None and not self.side.held(began) and any(began - ECHO_TAIL_S <= at <= began for at in self._voice_marks) and self.velody_spoke_around(ended)

    async def speaks_to_her(self, seg: Segment) -> bool:
        """Whether the last piece of ``seg``, heard while she spoke, is something he says into her words all the same: her name, an order, a stop, an answer of one
        word, and she is not saying that herself. If not, it is silence from here on."""
        stretch = seg.stretch
        piece = slice(max(stretch.skip, stretch.read), seg.size)
        self._transcribing = True
        try:
            text = (await self.deps.transcribe(wav_bytes(np.concatenate(stretch.frames[piece])))).strip()
        except Exception as exc:
            log.warning("stt failed: %s", exc)
            return True
        finally:
            self._transcribing = False
        n, saying = phrases.normalize(text), f"{self.assistant_text} {self.said}"
        hers = n in phrases.normalize(saying) if len(n) > 3 else n in map(phrases.normalize, saying.split())  # "네" is in many a word
        if n and not hers and (n in phrases.ALONE or n in BARE_STOPS or phrases.called(text) or phrases.requests(text) or phrases.withdraws(text) or self.deps.match_stop(text)):
            return True
        log.info("session %s dropped words that came and went with Velody's own: %s", self.id, text[:80])
        stretch.frames[piece] = [np.zeros_like(frame) for frame in stretch.frames[piece]]
        stretch.read = seg.size
        return False

    async def show_said(self, text: str, handed: Handed | None = None) -> None:
        """Show the boss's words at once, then swap in the corrected sentence when it is ready. When he goes on with a
        sentence, the whole of it takes the place of its first half."""
        seq = handed.seq if handed is not None else None
        if seq is None:
            self._said_seq += 1
            seq = self._said_seq
            if handed is not None:
                handed.seq = seq
        await self.send_json(msg("user_text", text=text, final=True, seq=seq))
        if self.deps.polish is not None:
            self._spawn(self.show_polished(text, seq))

    async def show_polished(self, text: str, seq: int) -> None:
        await handover.sentence_over()  # half a sentence is not worth a call of the model
        try:
            polished = (await self.deps.polish(text, list(self.transcript[-6:]))).strip()
        except Exception as exc:
            log.warning("caption correction failed: %s", exc)
            return
        if polished and polished != text and seq == self._said_seq:  # a newer sentence may be on screen
            await self.send_json(msg("user_text", text=polished, final=True, seq=seq))

    async def unshow_said(self, handed: Handed | None) -> None:
        """Take the caption down again: the words were not for Velody. A newer one stays."""
        if handed is not None and handed.seq == self._said_seq:
            await self.send_json(msg("user_text", text="", final=True, seq=self._said_seq))
            self._said_seq += 1  # a corrected sentence that comes now is not shown

    async def unheard(self, text: str, touched: bool = False) -> None:
        """Words that did not come through the microphone, handled as if the boss had said them. The conversation did
        not hear them, so it is muted and Velody answers. ``touched``: he touched a button the screen's model wrote."""
        if self.silent:
            return await self.support.heard(text, time.time(), held=True)
        if self.mode == "idle":
            self.mode = "tap"
            self.turn = TurnClock(started=self.deps.clock())
            await self.send_json(msg("mode", mode="tap", reason="say"))
        self._cut = True
        self.context["unheard"] = text
        self.busy_actions += 1
        try:
            if touched or self.mode != "continuous":
                await self.hold()
            await self.on_user_text(text, touched, began=self.deps.clock(), over_sound=bool(self.sounds), typed=True)
        finally:
            await self.work_ends()

    def approved_aloud(self, text: str, began: float | None) -> bool:
        """Whether ``text``, heard after the waiting question was asked and over no other sound, presses its first button:
        it is ``consent.APPROVAL``, nobody else is there to have said it, it is not her saying it, and the question has
        stood there long enough to be the one he means."""
        question = self.question
        return (
            question.by_word
            and began is not None
            and began - question.posted_at >= APPROVES_AFTER_S
            and consent.approves_aloud(text)
            and not self.has_guests()
            and not (consent.quotes_approval(f"{question.text} {self.assistant_text} {self.said}") and self.velody_spoke_around(began))
        )

    async def on_user_text(self, text: str, touched: bool = False, began: float | None = None, over_sound: bool = False, typed: bool = False) -> None:
        """``began``: when he started to say ``text`` (None: unknown, counted as now). ``over_sound``: music or a
        video played on the phone while it was heard, so the microphone may carry that and not him. ``typed``: it did
        not come through the microphone."""
        if self.deps.memory is not None:
            with spared("the corrections he has taught her"):
                text = self.deps.memory.apply_corrections(text)
        if self.deps.match_wake(text) or phrases.called(text):
            self.called_at = self.deps.clock()
        request = text
        handed = handover.current()
        show = lambda: self._spawn(self.show_said(text, handed))
        if self.mode == "idle":
            if not (self.wake and self.deps.match_wake(text)):
                return
            # "헤이 벨로디, 날씨 알려줘": wake, then handle what was asked as if said next.
            stripped = self.deps.strip_wake(text)
            request = stripped if stripped is not None else phrases.without_call(text)  # "날씨 알려줘 벨로디"
            await self.show_said(text, handed)
            show = lambda: None
            self.wake_request = request
            await self.set_mode("continuous", "wake")
            self.wake_request = ""
            if not request:
                return
        if self.support is not None and support.wish(text) is not None:
            await handover.sentence_over()  # "대화 지원 켜" may go on with "지 마"
            if (on := support.wish(text)) is not None and on != self.silent:
                await self.show_said(text, handed)
                return await self.support.switch(on, support.occasion(text))
        line = ("user", text)
        self.transcript.append(line)
        if handed is not None:
            handed.words, handed.line = text, line
        words = self.side.handed_over(
            request, line, show, lambda: self.keep_said(text, touched), typed=touched or self.context.get("unheard") == text, unshow=lambda: self._spawn(self.unshow_said(handed))
        )
        if not await self.side.lets_in(words):
            return
        if self.mode == "continuous" and self.deps.match_stop(text) or self.question is not None and not touched:
            await handover.sentence_over()  # neither a goodbye nor an answer can be taken back
        if self.mode == "continuous" and self.deps.match_stop(text):
            if self.deps.on_control is not None:
                await self.deps.on_control(self, {"type": "goodbye"})
            await self.end_question(None)  # a question nobody answers now is over, whatever is said next
            if self.deps.synthesize is not None:
                await self.speak(phrases.another(GOODBYES, self.said), then_idle=True)
            else:
                self.close_after_speech = True
                await self.set_mode("idle", "stop_phrase")
            return
        if self.question is not None and not touched:
            bare_call = self.deps.strip_wake(text) == "" or (phrases.called(text) and not phrases.without_call(text).strip())
            # What the boss himself says in reply is the answer; whoever asked decides what it means. Words a page
            # wrote for him are not his answer, nor a call of her name alone, nor words he began before the question
            # was asked, nor anything heard while music or a video plays (lyrics, dialogue): only a button answers
            # then. They go on as any other words do.
            if (began is None or began >= self.question.posted_at) and not bare_call and not over_sound:
                if self.deps.match_stop(text) or phrases.normalize(text) in BARE_STOPS:
                    await self.end_question(None)  # "그만" to a question is not its answer: the question is dropped
                    if self.mode == "tap" and phrases.normalize(text) in BARE_STOPS:
                        return
                elif not typed and self.approved_aloud(text, began):
                    log.info("session %s question %s approved by voice", self.id, self.question.id)
                    await self.end_question(Pressed(self.question.buttons[0]["answer"], self.question.id))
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
            if over_sound and handed is None:  # else the request knows it
                self.context.setdefault("over_sound", []).append(text)  # it may be the song or the video that said it
            self._spawn(self.act(text))
        else:
            self.side.judged(text, "nobody read them")

    def keep_said(self, text: str, touched: bool) -> None:
        if self.deps.memory is None:
            return
        with spared("keeping what he said"):
            # What is written on a button is not the boss's own way to put it: nothing is learned about him from it.
            self.deps.memory.record("system" if touched or self.has_guests() else "user", text, self.id)  # nor from what a guest says
        self.user_turns += 1
        if self.user_turns % DISTILL_EVERY == 0:
            task = asyncio.create_task(self.distill())  # not one of the session: it goes on when the phone hangs up
            _learning.add(task)
            task.add_done_callback(_learning.discard)

    async def act(self, text: str) -> None:
        try:
            if (handed := handover.current()) is not None:
                handed.enter()
            await self.deps.on_user_text(self, text)
        except Exception:
            log.exception("session %s action failed", self.id)
            await self.report("앗, 그건 하다가 막혔어요. 한 번만 다시 말씀해 주세요.")
        finally:
            if not handover.withdrawn():
                self.side.done_with(text)  # unless the router has told before
            await self.work_ends()

    async def work_ends(self) -> None:
        """Whatever was counted in ``busy_actions`` ends here, done or taken back: the last one gives the conversation back."""
        self.busy_actions -= 1
        await self.release()
        if self.state == "thinking" and not self.busy_actions:
            await self.rest()  # a conversation that was not muted has nothing to be given back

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
            if self.support is None and self.deps.support is not None:
                self.support = self.deps.support(self)  # before anything that waited for this phone is told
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
                if self.deps.on_control is not None:
                    if mode == "idle":
                        await self.deps.on_control(self, {"type": "cancel"})
                    elif mode != self.mode and data.get("reason") != "mute":
                        await self.deps.on_control(self, data)
                await self.set_mode(mode, str(data.get("reason") or "phone"))
        elif kind == "release":
            if self.turn.held and self.silent:
                self.support.flush(held=True)
                return await self.set_mode("idle", "turn_end")
            if self.turn.held:
                self.turn.held, self.turn.let_go_at = False, self.deps.clock()
                self.close_speech()  # he has let go: nothing more of him comes, so no pause has to be waited for
        elif kind == "location":
            self.location = None if data.get("off") else {k: data.get(k) for k in ("lat", "lon", "accuracy")}
            if self.device and self.deps.on_control is not None:
                await self.deps.on_control(self, data)
        elif kind == "ping":
            await self.send_json(msg("pong", t=data.get("t")))
        elif kind == "answer":
            await self.on_answer(data)
        elif kind == "aecho":
            # What the phone's conversation audio really has now (its echo canceller attached, or not): this
            # replaces whatever was declared for a conversation.
            self._aecho_declared = False
            listened = self.only_listens
            self.aecho, self.in_car = bool(data.get("aecho")), bool(data.get("car"))
            if self.only_listens and not listened:
                self.fall_silent()  # he holds the screen, and only now is it known that it is his car
            if "mic" in data:
                log.info("session %s audio: microphone %.20s, sound %.20s, echo cancelled %s%s", self.id, data["mic"], data.get("output"), self.aecho, ", in a car" * self.in_car)
        elif kind == "say":
            if text := str(data.get("text") or "").strip():
                await self.unheard(text, touched=True)
        elif kind == "video":
            await self.video_reported(bool(data.get("playing")))
        elif kind in ("music", "playback", "models", "set_model", "navigation", *CONNECTING):
            if kind == "playback":
                self.side.plays(data)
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
        self._tasks = [asyncio.create_task(self.guarded(name)) for name in ("ticker", "hearing")]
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
            await self.sentence_ends(line_lost=True)
            await self.end_question(None)  # nobody is left to answer
            for task in self._tasks:
                task.cancel()
            if self.support is not None:
                self.support.close()


class Gateway:
    def __init__(self, deps: Deps, token: str):
        self.deps = deps
        self.token = token
        self.sessions: dict[str, PhoneSession] = {}

    def process_request(self, connection: ServerConnection, request):
        path, _, query = request.path.partition("?")
        if path == "/health":
            return connection.respond(200, json.dumps({"ok": True, "sessions": len(self.sessions), "busy": any(s.busy() for s in self.sessions.values())}) + "\n")
        if path == "/v1/operator":
            host = (connection.remote_address or ("",))[0]
            if host not in ("127.0.0.1", "::1"):
                return connection.respond(403, "operator is local only\n")
        elif path != "/v1/voice":
            return connection.respond(404, "not found\n")
        params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
        # A browser always says which page asks, the app never does: no page gets in by the address of the phone it is open on.
        named = "Origin" not in request.headers and access.trusted((connection.remote_address or ("",))[0])
        if not (named or secrets.compare_digest(params.get("token", ""), self.token)):
            return connection.respond(401, "bad token\n")
        return None

    async def operator(self, ws: ServerConnection) -> None:
        """Workstation-side typed input into the newest phone session.

        ``{"type": "inject", "text": "..."}`` is handled exactly as if the boss had
        said it on the phone (memory, router, actions, spoken report). Local only."""
        async for raw in ws:
            try:
                data = json.loads(raw)
            except TypeError, ValueError:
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
        async with serve(self.handler, host, port, process_request=self.process_request, max_size=2**22, ping_interval=20, ping_timeout=40) as server:
            log.info("velody gateway on %s:%d", host, port)
            if self.deps.on_start is not None:
                self.deps.on_start()
            await server.serve_forever()


# ------------------------------------------------------------------ wiring


async def overhear(wav: bytes, words: str = "", url: str = "http://127.0.0.1:8130/transcribe") -> str:
    """What is said around him: with the names and terms that are likely to occur, and without a trace in the log of the recogniser."""
    return await stt_transcribe(wav, url, words=words, private=True)


async def stt_transcribe(wav: bytes, url: str = "http://127.0.0.1:8130/transcribe", **more) -> str:
    import urllib.request

    payload = json.dumps({"audio_wav_b64": base64.b64encode(wav).decode("ascii"), **more}).encode("utf-8")

    def call() -> str:
        req = urllib.request.Request(url, data=payload, headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=30) as resp:
            return str(json.loads(resp.read().decode("utf-8")).get("text") or "")

    return await asyncio.to_thread(call)


_tts_cache: dict[str, np.ndarray] = {}


async def tts_synthesize(text: str, base: str = "http://127.0.0.1:18765") -> np.ndarray:
    """Workstation TTS (Libra)."""
    import urllib.request

    if text in _tts_cache:
        return _tts_cache[text]

    def call() -> np.ndarray:
        req = urllib.request.Request(base + "/synth", data=json.dumps({"text": text}).encode("utf-8"), headers={"Content-Type": "application/json"})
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
    with spared("her whole memory"):
        import memory as memory_mod
        import roles

        def llm(messages, json_mode=False):
            return roles.call_role("quick", messages, max_tokens=900, json_mode=json_mode).text

        memory = memory_mod.Memory(llm=llm)
    deps = Deps(
        synthesize=tts_synthesize,
        transcribe=stt_transcribe,
        overhear=overhear,
        match_wake=phrases.match_wake,
        match_stop=phrases.match_stop,
        strip_wake=phrases.strip_wake,
        memory=memory,
        for_her=side_talk.ask_ear,
        singing=side_talk.ask_singing,
    )
    import actions

    installed = actions.install(deps)
    deps.to_stage = installed.stage._send  # the stage's own line: fire and forget
    return deps


def no_code(record: logging.LogRecord) -> bool:
    """Whether a trace of the phone's socket may be written: not when it shows what a sign-in page has sent back."""
    return not any(b'"signed_in"' in bytes(getattr(arg, "data", None) or b"") for arg in record.args or ())


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    if os.environ.get("VELODY_DEBUG_LOG") == "1":
        logging.getLogger().setLevel(logging.DEBUG)  # protocol-level traces of the phone sockets
        logging.getLogger("websockets.server").addFilter(no_code)
    access.load()
    gateway = Gateway(make_deps(), load_token())
    port = int(os.environ.get("VELODY_GATEWAY_PORT", GATEWAY_PORT))
    asyncio.run(gateway.serve(port=port))


if __name__ == "__main__":
    main()
