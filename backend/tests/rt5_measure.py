#!/usr/bin/env python3
"""RT5 measurement (#88): from the boss's last word to the first sound of the real answer, and what a pause in a sentence does.

    rt5_measure.py record                                                           Haru's answers, once
    rt5_measure.py times <backend dir> <backend dir> [tap|continuous] [how many]    whole sentences
    rt5_measure.py pauses <backend dir> <backend dir>                               sentences with a pause in the middle
    rt5_measure.py songs <backend dir> <backend dir> [first] [behind the last]      from his words to the song (#156), as he said them and as they were heard; RT5_CACHED=1: with what he has heard before in the cache

Every sentence goes to a private gateway of each commit in turn, the first one changing places. Real are recognition, the mind, the
voice, the weather, his tabs, the look-ups of the stage and the search for songs. Played are what would have an effect: the agent, the
app's changes, the downloads and the screen; memory and state are copies. The boss is the workstation's voice, sent at the pace it
is spoken. Haru has two seats and one is his, so what it answers to each sentence is recorded once, frame by frame, and played to both
commits. Everything stands still while he talks to Velody (``busy``). Not part of the suite.
"""

import asyncio
import contextlib
import fcntl
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace

SENTENCES = {
    "chat": ("오늘 좀 피곤하네.", "나 방금 산책하고 왔어.", "요즘 잠이 잘 안 와.", "너는 겨울이 좋아 여름이 좋아?", "오늘 점심은 김치찌개 먹었어.",
             "주말에 뭐 하면 좋을까?", "나 오늘 칭찬받았어.", "심심한데 재미있는 얘기 해 줘.", "커피를 너무 많이 마셨나 봐.", "크리스마스 분위기 나네."),
    "weather": ("내일 부산에 비 와?", "지금 밖에 추워?", "주말 날씨 어때?", "오늘 미세먼지 어때?", "모레 서울 날씨 알려 줘.",
                "오늘 저녁에 우산 챙겨야 돼?", "내일 아침 기온 몇 도야?", "이번 주에 눈 와?", "제주도 날씨 어때?", "오늘 뭐 입고 나갈까?"),
    "status": ("지금 돌아가는 작업들 어때?", "내가 결정해야 하는 거 있어?", "벨로디 탭 지금 뭐 하고 있어?", "어떤 탭이 막혀 있어?", "작업 상황 짧게 알려 줘.",
               "지금 몇 시야?", "끝난 작업 있어?", "오늘 며칠이지?", "세션 몇 개 돌고 있어?", "지금 내가 어디에 있지?"),
    "music": ("음악 꺼 줘.", "아이유 밤편지 틀어 줘.", "신나는 노래 틀어 줘.", "다음 곡으로 넘겨 줘.", "비 오는 날 듣기 좋은 노래 골라 줘.",
              "뉴진스 노래 틀어 줘.", "노래 잠깐 멈춰 줘.", "잔잔한 피아노 곡 틀어 줘.", "버스커버스커 벚꽃 엔딩 틀어 줘.", "화면 치워 줘."),
    "research": ("에펠탑 높이가 얼마야?", "세종대왕은 언제 태어났어?", "지금 환율 얼마야?", "블랙홀은 어떻게 생기는 거야?", "대한민국 인구가 몇 명이야?",
                 "올해 노벨 문학상 누가 받았어?", "비트코인 지금 얼마야?", "한라산 높이 알려 줘.", "김치는 언제부터 빨개졌어?", "달까지 거리가 얼마나 돼?"),
}
# From the gateway's log of 2026-12-23. Every one costs about ten searches and a download from his address: a handful at a time.
SONGS = ("여름 안에서 노래 틀어", "쿠바투의 엔젤 바이트 노래 틀어줘", "아이유 노래 틀어줘.", "이디엠 장르 이디엠 장르 노래", "유세라핌의 안티프레즐 노래 틀어줘", "난 알아요 노래 틀어 주",
         "아일릿의 체포와 개서 노래 틀어줘", "Save your tears weekend의 노래 틀어줘", "탄 소년단의 보이스 윌 러브 노래 틀어", "노래 틀어줘", "2NE1 내가 제일 잘나가 노래 틀어줘",
         "꿈꾸던 어른이 되었나요? 노래 틀어줘.", "류진스의 하우스윗 노래 틀어", "이 애매한 바빌론 노래 틀어", "크레이나의 사쿠란보 노래 틀어", "아기 상어 핑크퐁 노래 틀어줘.",
         "위켄드의 대표적인 노래가 듣고 싶어", "응 다시 찾아줘 엔젤바이트 투머로우 바이 투게더의 엔젤바이트")
HALVES = (("내일 부산에", "비 오는지 알려 줘."), ("빌드 탭에 테스트 돌리라고 해.", "그리고 배포는 하지 말라고 해."), ("에펠탑 말고", "남산타워 높이가 얼마야?"),
          ("아이유 노래 중에서", "밤편지 틀어 줘."), ("오늘 저녁에 말이야", "우산 챙겨야 될까?"), ("지금 돌아가는 작업 중에", "막혀 있는 거 있어?"),
          ("나 오늘 좀 피곤한데", "잔잔한 노래 하나 틀어 줘."), ("음악 꺼 줘.", "아니다 그냥 소리만 줄여 줘."), ("배포 탭에 재시작하라고 해", "줄 필요는 없어."),
          ("내일 아침 일곱 시에", "회의 있는 거 기억해 줘."))
PAUSES = (0.5, 0.8, 1.1, 1.4)
LISTEN_S = 20.0
RECORDINGS = Path.home() / ".cache/velody-rt5/haru"
SEAT = Path.home() / ".cache/velody-haru.lock"  # of all who measure with the real Haru, one at a time


def recording(parts: tuple) -> Path:
    return RECORDINGS / f"{hashlib.sha1(repr(parts).encode()).hexdigest()[:16]}.npz"


def busy() -> bool:
    """Whether the boss talks to Velody, by the last thing the gateway in service wrote about his phone."""
    lines = subprocess.run(["journalctl", "--user", "-u", "velody-gateway", "--since", "-6h", "-o", "cat", "--no-pager"], capture_output=True, text=True).stdout.splitlines()
    last = next((line for line in reversed(lines) if " mode " in line and " -> " in line or "phone connected" in line or "phone disconnected" in line), "")
    return " -> " in last and " -> idle" not in last


# --------------------------------------------------------------- the gateway of one commit


def tell(kind: str, **about) -> None:
    print(json.dumps({"kind": kind, "at": time.monotonic(), **about}, ensure_ascii=False), flush=True)


async def serve(backend: Path, folder: Path, songs: bool) -> None:
    sys.path[:0] = [str(backend), str(backend / "stage")]
    os.environ["VELODY_MEMORY_DB"] = str(folder / "memory.db")
    shutil.copy(Path.home() / ".local/share/velody/memory.db", folder / "memory.db")
    import actions
    import answer
    import numpy as np
    from haru_realtime import FRAME_SAMPLES, Frame
    import lookup
    import memory
    import model_choice
    import music
    import phrases
    import rex_observer
    import roles
    import voice_gateway
    import weather
    import websockets
    from test_actions import FakeAgent
    from streams import is_look

    actions.STATE_FILE = folder / "state.json"
    loop, looks = asyncio.get_running_loop(), {}

    def timed(kind, call, name):
        async def wrapped(*args, **how):
            start = time.monotonic()
            result = await call(*args, **how)
            tell(kind, start=start, what=name(args, result))
            return result

        return wrapped

    class Stage:
        connected, count = True, 0

        def show(self, device, ask, *, data=None, look_up=False, location=None, optional=False, **_):
            Stage.count += 1
            moment = f"m{Stage.count}"
            tell("effect", what=f"show {ask}", optional=optional)
            if look_up:
                looks[moment] = loop.create_future()
                self.finding = asyncio.ensure_future(self.find(moment, ask, location))
            return moment

        async def find(self, moment, ask, location):
            """As ``director._look`` tells the voice."""
            found = {}
            with contextlib.suppress(Exception):
                async for found in lookup.look_up_stream(ask, model_choice.chosen("fast"), None, location, ""):
                    facts = found.keys() - {"now", "asked", "not_found", "pending", "materials"}
                    if facts and all(map(is_look, found.get("pending") or ())):
                        break
            looks[moment].set_result({k: v for k, v in found.items() if k not in ("materials", "pending")})

        async def looked_up(self, moment, limit):
            with contextlib.suppress(asyncio.TimeoutError):
                return await asyncio.wait_for(asyncio.shield(looks[moment]), limit)

        def __getattr__(self, name):
            return lambda *args, **how: tell("effect", what=name)

    class Mind:
        call_role = staticmethod(roles.call_role)

        @staticmethod
        def stream_role(role, messages, *args, **how):
            start, first = time.monotonic(), None
            try:
                for piece in roles.stream_role(role, messages, *args, **how):
                    if piece and first is None:
                        first = time.monotonic()
                    yield piece
            finally:
                tell("mind", start=start, first=first, thinks=bool(how.get("thinks")))

    played = SimpleNamespace(**{name: getattr(music, name) for name in dir(music) if not name.startswith("__")})
    played.lyrics, played.prepare, played.warm, played.here = lambda *a: [], lambda track: folder / f"{track}.m4a", lambda: None, lambda track: False
    transcribe, cache, words = voice_gateway.stt_transcribe, folder / "music", {}
    if songs:
        shutil.copy(Path.home() / ".local/share/velody/state.json", folder / "state.json")  # what he has heard lately is not picked again

        def noted(kind, call, name):
            def wrapped(*args):
                start = time.monotonic()
                try:
                    return call(*args)
                finally:
                    tell(kind, start=start, what=name(args))

            return wrapped

        played.here = lambda track: (cache / f"{track}.m4a").exists()
        played.search = noted("search", music.search, lambda args: args[0])
        played.lyrics = noted("lyrics", music.lyrics, lambda args: args[0])
        played.prepare = noted("fetch", lambda track: music.prepare(track, cache), lambda args: args[0])

        async def transcribe(wav):
            text = await voice_gateway.stt_transcribe(wav)
            return words["text"] if len(wav) / 2 > 0.85 * words["long"] else text  # what was understood then, not what is understood now

    class Haru:
        """What it answered to this very sound when it was recorded."""

        now = None

        def __init__(self):
            self.temperature, self.index = 0.7, 0

        async def open(self, card, ref, speak_first=False):
            self.recorded = None if speak_first else Haru.now
            self.voice, self.text = (self.recorded["voice"], self.recorded["text"]) if self.recorded else ((), ())
            self.took = float(np.median(self.recorded["took"])) if self.recorded else 0.05

        async def step(self, frame):
            at, self.index = self.index, self.index + 1
            await asyncio.sleep(self.took)
            if at >= len(self.voice):
                return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", self.index)
            return Frame(self.voice[at], str(self.text[at]), self.index)

        async def close(self):
            pass

    async def on_control(session, data):
        if data.get("type") == "hello":
            Haru.now = np.load(data["device"].split(" ", 1)[1])
            if songs:
                shutil.rmtree(cache, ignore_errors=True)
                if os.environ.get("RT5_CACHED"):  # as if his cache were here: of these files nothing but their names is needed
                    cache.mkdir()
                    for file in (Path.home() / ".local/share/velody/music").glob("*.m4a"):
                        (cache / file.name).touch()
                words.update(text=str(Haru.now["words"]), long=int(Haru.now["long"]))
        await lane.on_control(session, data)

    deps = voice_gateway.Deps(
        haru_factory=Haru, reference_wav=lambda: voice_gateway.REF_VOICE.read_bytes(),
        transcribe=timed("heard", transcribe, lambda args, text: text),
        synthesize=timed("voiced", voice_gateway.tts_synthesize, lambda args, audio: args[0]),
        match_wake=phrases.match_wake, match_stop=phrases.match_stop, strip_wake=phrases.strip_wake, is_check=phrases.needs_checking, memory=memory.Memory(llm=lambda *a, **k: "{}"))
    with contextlib.suppress(ImportError):  # commits before #111 have none
        import side_talk
        deps.for_her = side_talk.ask_ear
    lane = actions.Actions(deps, roles=Mind, weather=weather, stage=Stage(), music=played, observer=rex_observer.RexObserver(),
                           agent=FakeAgent())
    lane.agent.heard = SimpleNamespace(append=lambda order: tell("effect", what=f"agent {order}"))
    lane.watch_dev = lambda: None
    if songs:
        async def alone(*_):
            """The songs that follow are not fetched."""

        lane.prefetch = alone
    handle, lane.find = lane.on_user_text, timed("found", lane.find, lambda args, result: args[2].get("tool"))

    async def handed(session, text):
        tell("handed", what=text)
        await handle(session, text)

    deps.on_user_text, deps.on_control, deps.polish = handed, on_control, None
    Phone, take = voice_gateway.PhoneSession, answer.Answer._take

    async def taken(self, key, value, complete):
        if key == "template":
            tell("decided", what=value, heard=self.turn.heard)
        return await take(self, key, value, complete)

    answer.Answer._take = taken
    send_audio, ack, ask, send_json = Phone.send_audio, Phone.ack, Phone.ask, Phone.send_json

    async def heard_by_him(self, pcm):
        await send_audio(self, pcm)
        if voice_gateway.rms(voice_gateway.pcm16_to_f32(pcm)) > voice_gateway.VOICE_RMS:
            source = ("bridge" if getattr(self, "bridging", False) else "answer") if self.clip_playing else "haru"
            if source != self.__dict__.get("source") or time.monotonic() - self.__dict__.get("source_at", 0) > 1.0:
                tell("sound", what=source, said=self.said if self.clip_playing else self.assistant_text)
            self.source, self.source_at = source, time.monotonic()

    async def bridged(self, text):
        self.bridging = True
        try:
            await ack(self, text)
        finally:
            self.bridging = False

    async def asked(self, text, *args, **how):
        tell("effect", what=f"question {text}")
        return await ask(self, text, *args, **how)

    async def sent(self, payload):
        if '"type": "music"' in payload:
            message = json.loads(payload)
            tell("effect", what=f"music {message['action']}", track={key: (message.get("track") or {}).get(key) for key in ("id", "title", "artist", "video")},
                 tracks=[f"{t.get('artist')} - {t.get('title')}" for t in message.get("tracks") or []])
        elif '"type": "error"' in payload:
            tell("trouble", what=payload)
        await send_json(self, payload)

    Phone.send_audio, Phone.ack, Phone.ask, Phone.send_json = heard_by_him, bridged, asked, sent
    gateway = voice_gateway.Gateway(deps, "measure")
    server = await websockets.serve(gateway.handler, "127.0.0.1", 0, process_request=gateway.process_request)
    tell("ready", port=server.sockets[0].getsockname()[1])
    await asyncio.Future()


# ------------------------------------------------------------------------------ the boss


class Side:
    """The gateway of one commit, and what it tells."""

    def __init__(self, backend: str):
        self.backend, self.events, self.changed = backend, [], asyncio.Event()

    async def start(self, folder: Path, what: str) -> "Side":
        folder.mkdir()
        self.process = await asyncio.create_subprocess_exec(sys.executable, __file__, "serve", self.backend, str(folder), what, stdout=asyncio.subprocess.PIPE,
                                                            stderr=(folder.parent / f"{folder.name}.log").open("w"), limit=1 << 24)
        self.reading = asyncio.create_task(self.read())
        while not self.events:
            await asyncio.sleep(0.1)
        self.port = self.events[0]["port"]
        return self

    async def read(self) -> None:
        async for line in self.process.stdout:
            with contextlib.suppress(ValueError):
                self.events.append(json.loads(line))


async def nobody_talks() -> None:
    while await asyncio.to_thread(busy):
        await asyncio.sleep(5)


async def record() -> None:
    """What the real Haru answers to every sentence, driven as the gateway drives it."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    import numpy as np
    from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, HaruSession
    from voice_gateway import HARU_URL, REF_VOICE, HearingGate, build_card, tts_synthesize

    async def voice(text):
        audio = await tts_synthesize(text)
        loud = np.nonzero(np.abs(audio) > 0.02)[0]
        return audio[loud[0]:loud[-1] + 1]

    async def one(audio):
        haru, gate, out, took = HaruSession(HARU_URL), HearingGate(), [], []
        await haru.open(build_card(), REF_VOICE.read_bytes())
        try:
            start = time.monotonic()
            for at in range(len(audio) // FRAME_SAMPLES):
                await asyncio.sleep(start + (at + 1) * FRAME_SAMPLES / SAMPLE_RATE - time.monotonic())
                for frame in gate.feed(audio[at * FRAME_SAMPLES:(at + 1) * FRAME_SAMPLES]):
                    before = time.monotonic()
                    out.append(await asyncio.wait_for(haru.step(frame), 10))
                    took.append(time.monotonic() - before)
        finally:
            await haru.close()
        return out, took

    RECORDINGS.mkdir(parents=True, exist_ok=True)
    everything = [((text,), n) for n, text in enumerate(text for texts in zip(*SENTENCES.values()) for text in texts)]
    everything += [((half, pause, rest), n) for n, (pause, (half, rest)) in enumerate((pause, halves) for halves in HALVES for pause in PAUSES)]
    for parts, n in everything:
        if recording(parts).exists():
            continue
        spoken = [np.zeros(int(part * SAMPLE_RATE), np.float32) if isinstance(part, float) else await voice(part) for part in parts]
        lead = np.zeros(int((0.8 + n % 7 * 0.019) * SAMPLE_RATE), np.float32)
        ends = np.cumsum([len(lead), *map(len, spoken)])[1:] / SAMPLE_RATE
        while not recording(parts).exists():
            await nobody_talks()
            with SEAT.open("w") as seat:
                await asyncio.to_thread(fcntl.flock, seat, fcntl.LOCK_EX)
                if await asyncio.to_thread(busy):
                    continue
                work = asyncio.create_task(one(np.concatenate([lead, *spoken, np.zeros(5 * SAMPLE_RATE, np.float32)])))
                while not work.done():
                    await asyncio.wait({work}, timeout=0.3)
                    if not work.done() and await asyncio.to_thread(busy):
                        work.cancel()  # the seat is his
                        await asyncio.wait({work})
            if work.cancelled() or work.exception():
                print("again:", parts, "he talks" if work.cancelled() else work.exception(), flush=True)
                await asyncio.sleep(5)
                continue
            out, took = work.result()
            np.savez_compressed(recording(parts), said=np.concatenate([lead, *spoken]), ends=ends[::2] if len(parts) > 1 else ends, voice=np.array([f.audio for f in out], np.float32),
                                text=np.array([f.text for f in out]), took=np.array(took))
        print("recorded", parts, flush=True)


async def said(side: Side, parts: tuple, mode: str, where: dict) -> dict:
    """Says ``parts`` (texts, or seconds of silence); returns what became of it, in seconds after his last word."""
    import numpy as np
    import websockets
    from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, f32_to_pcm16

    while side.events[-1]["at"] > time.monotonic() - 1.5:
        await asyncio.sleep(0.2)  # what is left of the sentence before
    await nobody_talks()
    recorded = np.load(recording(parts))
    ends = list(map(float, recorded["ends"]))
    audio = np.concatenate([recorded["said"], np.zeros(int(LISTEN_S * SAMPLE_RATE), np.float32)])
    said.count = getattr(said, "count", 0) + 1  # another phone each time: nothing of an earlier conversation comes along
    since = len(side.events)
    async with websockets.connect(f"ws://127.0.0.1:{side.port}/v1/voice?token=measure", max_size=None) as phone:
        async def listen():
            async for _ in phone:
                pass

        listening = asyncio.create_task(listen())
        await phone.send(json.dumps({"type": "hello", "device": f"{said.count} {recording(parts)}", "mode": mode, "wake": False, "aecho": True, "location": where}))
        await asyncio.sleep(0.5)
        start = time.monotonic()
        for at in range(len(audio) // FRAME_SAMPLES):
            await asyncio.sleep(start + (at + 1) * FRAME_SAMPLES / SAMPLE_RATE - time.monotonic())
            await phone.send(f32_to_pcm16(audio[at * FRAME_SAMPLES:(at + 1) * FRAME_SAMPLES]))
            if time.monotonic() - start - ends[-1] > 3.5 and any(e["kind"] == "sound" and e["what"] == "answer" for e in side.events[since:]):
                break
        listening.cancel()
    last = start + ends[-1]
    events = [{**e, "at": round(e["at"] - last, 3), **({"start": round(e["start"] - last, 3)} if "start" in e else {}),
               **({"first": round(e["first"] - last, 3)} if e.get("first") else {})} for e in side.events[since:]]
    return {"ends": [round(start + end - last, 3) for end in ends], "events": events}


async def asks_for_a_song(side: Side, text: str, where: dict) -> dict:
    """Says ``text`` and presses the first button 3 s after a proposal; when what happened, in seconds after his last word."""
    import numpy as np
    import websockets
    from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, f32_to_pcm16
    from voice_gateway import tts_synthesize

    if not recording((text,)).exists():
        audio = await tts_synthesize(text)
        loud = np.nonzero(np.abs(audio) > 0.02)[0]
        spoken = np.concatenate([np.zeros(int(0.8 * SAMPLE_RATE), np.float32), audio[loud[0]:loud[-1] + 1]])
        np.savez_compressed(recording((text,)), said=spoken, voice=np.zeros((0, FRAME_SAMPLES), np.float32), text=np.array([], str), took=np.array([0.05]),
                            words=text, long=loud[-1] + 1 - loud[0])
    while side.events[-1]["at"] > time.monotonic() - 6:
        await asyncio.sleep(0.2)  # a fetch of the sentence before
    await nobody_talks()
    spoken = np.load(recording((text,)))["said"]
    audio = np.concatenate([spoken, np.zeros(60 * SAMPLE_RATE, np.float32)])
    said.count = getattr(said, "count", 0) + 1
    since, times = len(side.events), {}
    async with websockets.connect(f"ws://127.0.0.1:{side.port}/v1/voice?token=measure", max_size=None) as phone:
        async def listen():
            async for raw in phone:
                message = json.loads(raw) if isinstance(raw, str) else {}
                if message.get("type") == "question" and message.get("buttons") and not message.get("done") and "asked" not in times:
                    times["asked"], times["question"] = time.monotonic(), message["text"]
                    await asyncio.sleep(3)
                    times["pressed"] = time.monotonic()
                    await phone.send(json.dumps({"type": "answer", "id": message["id"], "answer": message["buttons"][0]["answer"]}))
                elif message.get("type") == "music" and message.get("action") == "play":
                    times["played"], times["track"] = time.monotonic(), message["track"]

        listening = asyncio.create_task(listen())
        await phone.send(json.dumps({"type": "hello", "device": f"{said.count} {recording((text,))}", "mode": "tap", "wake": False, "aecho": True, "location": where}))
        await asyncio.sleep(0.5)
        start = time.monotonic()
        for at in range(len(audio) // FRAME_SAMPLES):
            await asyncio.sleep(start + (at + 1) * FRAME_SAMPLES / SAMPLE_RATE - time.monotonic())
            await phone.send(f32_to_pcm16(audio[at * FRAME_SAMPLES:(at + 1) * FRAME_SAMPLES]))
            if "played" in times:
                break
        listening.cancel()
    last = start + len(spoken) / SAMPLE_RATE
    after = lambda at: None if at is None else round(at - last, 2)
    events = [{**e, "at": after(e["at"]), **({"start": after(e["start"])} if "start" in e else {})} for e in side.events[since:]]
    track, first = times.get("track") or {}, lambda kind, key="at", **about: next((e[key] for e in events if e["kind"] == kind and all(e.get(k) == v for k, v in about.items())), None)
    pressed = times.get("pressed")
    return {"asked": text, "played": after(times.get("played")), "proposed": after(times.get("asked")), "question": times.get("question"),
            "after_press": pressed and times.get("played") and round(times["played"] - pressed, 2),
            "handed": first("handed"), "search_from": first("found", "start", what="songs"), "found": first("found", what="songs"),
            "fetch_from": first("fetch", "start", what=track.get("id")), "fetched": first("fetch", what=track.get("id")), "searches": sum(e["kind"] == "search" for e in events),
            "fetches": sum(e["kind"] == "fetch" for e in events), "track": f"{track.get('artist')} - {track.get('title')}", "video": [track.get("id"), (track.get("video") or {}).get("title")],
            "said": [e.get("said") for e in events if e["kind"] == "sound"], "events": events}


def result(events: list[dict]) -> dict:
    """What each step took. The real answer is what Velody says, or Haru when it is left to it; "잠시만요" is none."""
    first = lambda kind, what=None, after=-99.0: next((e for e in events if e["kind"] == kind and e["at"] >= after and what in (None, e["what"])), None)
    handed, answer_, haru, bridge = (max((e for e in events if e["kind"] == "handed"), key=lambda e: e["at"], default=None),
                                     first("sound", "answer", 0.0), first("sound", "haru", 0.0), first("sound", "bridge"))
    decided = first("decided", after=handed["at"]) if handed else None
    real = answer_ or (haru if decided is None or decided["what"] in ("chat", "none", "recall") else None)
    # A song that is switched off, or a cleared screen, needs no words: the silence is the answer.
    heard = max((e for e in events if e["kind"] == "heard" and handed and e["at"] <= handed["at"] and e["what"]), key=lambda e: e["at"], default=None)
    found = [e for e in events if e["kind"] == "found"]
    voiced = next((e for e in events if e["kind"] == "voiced" and answer_ and e["what"] and answer_["said"].startswith(e["what"][:12]) and e["at"] <= answer_["at"]), None)
    minds = [e for e in events if e["kind"] == "mind" and (not real or e["start"] < real["at"])]
    return {"real": real and real["at"], "by": real and real["what"], "said": real and real["said"][:60], "bridge": bridge and bridge["at"], "haru": haru and haru["at"],
            "closed": heard and heard["start"], "heard": heard and heard["at"], "handed": handed and handed["at"], "decided": decided and decided["at"],
            "template": decided and decided["what"], "found_from": found[0]["start"] if found else None, "found": max((e["at"] for e in found), default=None),
            "voice_from": voiced and voiced["start"], "voiced": voiced and voiced["at"], "minds": len(minds), "thinks": sum(e["thinks"] for e in minds),
            "text": handed and handed["what"], "trouble": [e["what"] for e in events if e["kind"] == "trouble"]}


def spread(values: list) -> str:
    values = sorted(v for v in values if v is not None)
    if not values:
        return "-"
    return f"median {statistics.median(values):.2f}  p90 {values[min(len(values) - 1, round(0.9 * (len(values) - 1)))]:.2f}  under 2 s {sum(v < 2 for v in values)} of {len(values)}"


async def boss(what: str, folder: Path, dirs: list[str], mode: str, most: int) -> None:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    where = json.loads((Path.home() / ".local/share/velody/state.json").read_text()).get("location") or {"lat": 36.35, "lon": 127.38}  # a phone always tells it
    sides = [await Side(directory).start(folder / f"side{n}", what) for n, directory in enumerate(dirs)]
    log = Path(os.environ.get("RT5_LOG") or folder / "log.jsonl").open("a")  # noqa: ASYNC230  a tool for one
    try:
        if what == "songs":
            for n, text in list(enumerate(SONGS))[int(mode) if mode.isdigit() else 0:most]:
                for which in ((0, 1) if n % 2 else (1, 0)):
                    row = {"side": which, **await asks_for_a_song(sides[which], text, where)}
                    log.write(json.dumps(row, ensure_ascii=False) + "\n"), log.flush()
                    print({k: v for k, v in row.items() if k not in ("events", "said")}, flush=True)
        elif what == "times":
            asked = [(kind, texts[n]) for n in range(10) for kind, texts in SENTENCES.items()][:most]
            rows = [[], []]
            for n, (kind, text) in enumerate(asked):
                for which in ((0, 1) if n % 2 else (1, 0)):
                    out = await said(sides[which], (text,), mode, where)
                    row = {"kind": kind, "asked": text, "side": which, "mode": mode, **result(out["events"])}
                    log.write(json.dumps({**row, "events": out["events"]}, ensure_ascii=False) + "\n"), log.flush()
                    rows[which].append(row)
                    print(which, kind, text, {k: v for k, v in row.items() if k in ("real", "by", "handed", "decided", "template", "found", "said", "bridge")}, flush=True)
            for which, name in enumerate(dirs):
                print(f"\n{name}\n  all       {spread([r['real'] for r in rows[which]])}; without an answer {sum(r['real'] is None for r in rows[which])}")
                for kind in SENTENCES:
                    print(f"  {kind:9} {spread([r['real'] for r in rows[which] if r['kind'] == kind])}")
        else:
            cut = [{pause: [] for pause in PAUSES} for _ in dirs]
            for n, (pause, (half, rest)) in enumerate((pause, halves) for halves in HALVES for pause in PAUSES):
                for which in ((0, 1) if n % 2 else (1, 0)):
                    out = await said(sides[which], (half, pause, rest), mode, where)
                    early = [e for e in out["events"] if e["at"] < 0 and (e["kind"] == "effect" or e["kind"] == "sound" and e["at"] > out["ends"][0])]
                    texts = [e["what"] for e in out["events"] if e["kind"] == "handed"]
                    # Both halves have to be in the last request; recognition may spell them a little differently.
                    # When she has answered the first half in the pause, the second is handed over alone and the mind reads both.
                    read = texts[-1:] + [e["heard"] for e in out["events"] if e["kind"] == "decided"][-1:]
                    whole = any(len(text.replace(" ", "")) > 0.75 * len((half + rest).replace(" ", "")) for text in read)
                    acted = [e["what"] for e in early if e["kind"] == "effect" and not e.get("optional")]
                    spoke = [e["what"] for e in early if e["kind"] == "sound"]
                    cut[which][pause].append((not whole or bool(acted), bool(spoke)))
                    log.write(json.dumps({"pause": pause, "half": half, "rest": rest, "side": which, "whole": whole, "acted": acted, "spoke": spoke, "texts": texts, "events": out["events"]},
                                         ensure_ascii=False) + "\n"), log.flush()
                    print(which, pause, half, "|", rest, "->", "whole" if whole else "CUT", acted, spoke, texts, flush=True)
            for which, name in enumerate(dirs):
                print(f"\n{name}")
                for pause, rows in cut[which].items():
                    print(f"  pause {pause} s: cut or acted on {sum(c for c, _ in rows)} of {len(rows)}, she spoke before he had finished {sum(s for _, s in rows)}")
    finally:
        for side in sides:
            side.process.terminate()


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        asyncio.run(serve(Path(sys.argv[2]).resolve(), Path(sys.argv[3]), sys.argv[4] == "songs"))
    elif sys.argv[1] == "record":
        asyncio.run(record())
    else:
        with tempfile.TemporaryDirectory(delete="RT5_KEEP" not in os.environ) as folder_, contextlib.suppress(KeyboardInterrupt):
            asyncio.run(boss(sys.argv[1], Path(folder_), sys.argv[2:4], sys.argv[4] if len(sys.argv) > 4 else "tap", int(sys.argv[5]) if len(sys.argv) > 5 else 50))
