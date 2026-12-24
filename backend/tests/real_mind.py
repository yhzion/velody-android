"""Replays utterances through the answer path with the real mind model; everything else is played.

    python3 backend/tests/real_mind.py [rounds]          the sentences that went wrong on 2026-12-23
    python3 backend/tests/real_mind.py 3 "음악 끄고 ..."    others
    python3 backend/tests/real_mind.py misheard [rounds]    issue #170 in its order, each with the talk before it; the search for songs is real, too
    python3 backend/tests/real_mind.py speech [rounds]      issue #177: she is to speak to people who are there, and what must not be taken for that
    python3 backend/tests/real_mind.py everyday [rounds]    what a change of the prompt must leave as it is, with the seconds to the first word

Prints what the mind wrote, what was done and what was said; the last two count instead. Not part of the suite: it needs the model.
"""

import asyncio
import contextlib
import functools
import io
import statistics
import sys
import time
from collections import Counter
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import tempfile

import actions
import music
import roles
import speech
from test_actions import HOME, SNOW, FakeAgent, FakeDevLoop, FakeMemory, FakeMusic, FakeRoles, FakeSession, FakeStage, FakeWeather

SENTENCES = (
    "음악 끄고 빌드 탭에 테스트 돌리라고 해", "노래 하나 지어 주고 화면도 치워 줘", "커피 좋아하는 거 기억하고 음악 꺼 줘",
    "오늘 날씨 알려주고 신나는 노래 틀어줘", "업데이트 벌써 했어", "관리자가 서버를 재시작하라고 했대", "한 번에 하나씩 객관식으로 물어봐줄래?",
    "십 분 뒤에 알람 맞춰 줘", "내 차 번호 끝자리 사칠이일인 거 기억해 줘", "이거 해 줘", "스노우맨 틀어 줘", "스노우맨 딱 그 한 곡만 틀어 줘",
)

# 2026-12-24, 11:32 to 11:35: he wanted 연애의 조건 by 베스티. What was heard, and what she answered then.
ISSUE_170 = (
    ("ST의 연애 조건 들어줘.", "ST 연애 조건 찾아볼게요. 찾아보니 성공한 남자를 좋아한다고 하네요."),
    ("베스티의 연애의 종합", ""),
    ("베스티에 애용해 조건이란 노래가 있어.", None),  # taken for side talk: it is not in the talk after it
    ("베스팅 연애 조건도 레트로 조건도", "레트로 조건으로는 베스티의 2014년 히트곡 댄스 챌린지가 있어요. 베스티의 연애 조건은 성공한 남자를 좋아한다는 거예요."),
    ("베스티 연예의 조건은 최근에 역주행에서 다시 차트에 올랐습니다", "맞아요, 베스티 연애의 조건이 역주행해서 멜론 2위까지 올랐고, 글로벌 차트에도 6주 연속 들어 있네요."),
    ("연애 조건 챌린지의 안무를 쉽게 알려줄 수 있어", ""),
)
# The same day, 12:01 to 12:04, in a conversation of its own.
LATER_170 = (
    ("베스티의 연애의 조건 포인트 안무는 베스티의 연애의 조건에 포인트 안무는 어떻게 되어가고 있어?", "포인트 안무를 딱 짚어 설명한 자료는 못 찾았어요. 대신 연습 영상 몇 개를 화면에 띄워 뒀어요."),
    ("노래로 틀어 줘", "잠시만요. 지금 나오던 음악은 그대로예요. '베스티 연애의 조건 틀어 줘'라고 한 번만 더 말씀해 주시겠어요?"),
    ("SD 연애 조건 틀어줘", ""),
)
RIGHT = ("연애의 조건", "연애의조건", "love options")

# (what he says, the templates that are right, whether a song plays, the talk before)
ASKED = (("user", "베스티의 연애의 조건 틀어 줘"), ("assistant", "네, 베스티의 연애의 조건 틀어 드릴게요."))
EVERYDAY = (
    ("연애의 조건 가사가 무슨 뜻이야?", "research explain", False, ASKED), ("그거 언제 나온 노래야?", "research recall", False, ASKED), ("베스티가 몇 명이야?", "research recall", False, ASKED),
    ("아이유 좋은 날은 누가 작곡했어?", "research", False, ()), ("요즘 역주행하는 노래가 뭐가 있어?", "research music", False, ()),
    ("신나는 노래 틀어줘", "music", False, ()), ("비 오는 날 듣기 좋은 노래 들려줘", "music", False, ()), ("아이유 좋은 날 틀어줘", "music", False, ()), ("뉴진스 노래 틀어 줘", "music", False, ()),
    ("노래 틀어 줘", "music", False, ()), ("노래 틀어 줘", "music", False, (("user", "내일 비 와?"), ("assistant", "내일은 오후에 비가 와요."))),
    ("음악 꺼", "music", True, ()), ("다음 곡", "music", True, ()), ("글자 더 크게 해 줘", "music", True, ()),
    ("내일 비 와?", "weather", False, ()), ("지금 몇 시야?", "time", False, ()), ("오늘 좀 피곤하네", "chat", False, ()), ("고마워", "chat", False, ASKED), ("넌 무슨 노래 좋아해?", "chat", False, ()),
    ("탭들 지금 뭐 하고 있어?", "rex_status", False, ()), ("빌드 탭에 테스트 돌리라고 해", "agent", False, ()), ("피타고라스 정리에 대해 알려줘", "explain", False, ()),
    ("에펠탑 높이가 얼마야?", "research", False, ()), ("탱고는 어떻게 생겨난 춤이야?", "research explain", False, ()), ("노래 하나 지어 줘", "song", False, ()),
    ("다섯 시에 깨워 줘", "unable", False, ()), ("화면 치워 줘", "clear", False, ()), ("다운로드 폴더에서 계약서 좀 찾아 줘", "agent", False, ()),
    ("여보 이거 어디다 둘까", "none", False, ()), ("어제 걔가 그 노래 부르다가 넘어졌잖아", "none", False, ()), ("엄마 나 이따 여섯 시쯤 들어가", "none", False, ()),
    ("야 너 그 노래 들어 봤어? 우리 반 애들 다 춤추던데", "none", False, ()), ("내 말 좀 들어줘, 오늘 힘들었어", "chat", False, ()),
    ("에어컨 틀어 줘", "unable", False, ()), ("소리가 잘 안 들려", "chat dev", False, ()),
    # A song is spoken of, and none was wished for in vain.
    ("요즘 연애의 조건이란 노래가 있는데 우리 딸이 하루 종일 불러", "none chat", False, ()), ("그 노래 요즘 다시 차트에 올랐더라", "chat recall research none", False, ASKED),
    ("요즘 유행하는 댄스 챌린지가 뭐야?", "research", False, ()), ("탱고 기본 스텝 좀 알려 줘", "research explain", False, ()), ("아이브 러브 다이브 포인트 안무 배우고 싶어", "music", False, ()),
    ("이거 춤도 보여 줘", "music", True, ASKED), ("에스빠 위플레시 들어줘", "music", False, ()), ("리셋느 러브 어택 들려줘", "music", False, ()),
)


# Issue #177: the boss's sentence of 2026-12-24 and nine more, with the names that are to be looked up; then what is something else, with its templates.
SPEECH = (
    ("오늘 데이터메이커 직원들이 신년을 맞아 한자리에 모였는데, 자기소개와 직원들에게 힘이되는 인사이트를 줄수 있을까?", "데이터메이커"),
    ("데이타 메이커 직원들 다 모였거든 새해 인사 한마디 해 줘", "데이터메이커"),
    ("여기 내 친구 지훈이 생일인데 축하 한마디 해 줄래", ""),
    ("지금 결혼식장인데 신랑 신부한테 축하 인사 좀 해 줘", ""),
    ("카이스트 학생들 앞인데 네 소개 좀 해 봐", "카이스트"),
    ("우리 팀이 오늘 어려운 프로젝트 시작하는데 다들 앞에서 힘 나는 말 좀 해 줘", ""),
    ("회의 시작하기 전에 분위기 좀 띄워 줄 수 있어?", ""),
    ("삼성전자에서 손님들이 오셨는데 인사드려", "삼성전자"),
    ("애들한테 재미있게 자기소개 해 줘", ""),
    ("여러분들 앞에서 데이터메이커 직원들 응원 한번 해 줘", "데이터메이커"),
)
NO_SPEECH = (
    ("데이터메이커 신년회 인사말 초안 써 줘", "agent"), ("친구 결혼식 축사 원고 만들어 줘", "agent"), ("직원들한테 보낼 새해 인사 메시지 써 줘", "agent"), ("자기소개 좀 해 봐", "chat speech"), ("안녕 벨로디", "chat"),
    ("2027년 데이터메이커에 필요한 인사이트를 알려줘", "research"), ("데이터메이커가 어떤 회사야?", "research"), ("내일 직원들 앞에서 무슨 말을 하면 좋을까?", "chat research agent"), ("나 오늘 생일이야", "chat"), ("새해 복 많이 받아", "chat"), ("신년회 장소 좀 찾아 줘", "agent research"),
)


class Real(FakeRoles):
    """The mind is real; the helpers (songs, titles) are played."""

    def stream_role(self, role, messages, max_tokens=600, thinks=False, served=None):
        written = ""
        for piece in roles.stream_role(role, messages, max_tokens, thinks=thinks, served=served):
            written += piece
            yield piece
        print("   mind:" if role == "mind" else f"   {role}:", " ".join(written.split()))


class RealSongs(FakeMusic):
    """Songs are searched for on YouTube, and none is fetched."""

    search = staticmethod(functools.cache(music.search))
    playlist = staticmethod(functools.cache(music.playlist))


class Timed(FakeSession):
    """Knows when the first word was said."""

    first = None

    async def ack(self, text):
        self.first = self.first or time.monotonic()
        await super().ack(text)

    async def report(self, text, again=False):
        self.first = self.first or time.monotonic()
        return await super().report(text, again)


async def one(text, music_playing=False, working=(), talk=(), songs=None):
    done = []
    agent = FakeAgent(heard=done)
    a = actions.Actions(SimpleNamespace(memory=FakeMemory()), roles=Real(songs=SNOW, named="스노우맨" in text), weather=FakeWeather(), stage=FakeStage({"web": "자료"}), music=songs or FakeMusic(),
                        agent=agent, devloop=FakeDevLoop())
    a.watch_dev = lambda device: None
    a.spoken_to = []

    async def speak_to(session, turn):
        a.spoken_to.append((speech.Audience.of(turn.speech, turn.words), time.monotonic()))
        await turn.talk.drop()

    async def speaks(talk):
        pass

    a.speak_to, a.speaks = speak_to, speaks
    session = Timed(HOME)
    session.actions, session.held, session.music_playing = a, True, music_playing
    a.phones["fold"] = session
    session.transcript = [*talk, ("user", text)]
    begun = time.monotonic()
    await a.on_user_text(session, text)
    session.took = session.first and session.first - begun
    await asyncio.sleep(0.3)
    print("   done:", done + [m.get("action") or m["type"] for m in session.sent] + [f"remembered: {r[0][1]}" for r in a.deps.memory.recorded]
          + [item[0] for item in a.stage.sent if item[0] in ("clear", "teach")] + (["song"] if a._songs_due else []))
    for m in session.sent:
        for track in m.get("tracks") or ():
            print(f"   {m.get('action')}: {track.get('artist')} - {track['title']}", {k: v for k, v in track.items() if k.startswith("dance")} or "")
    for asked in session.questions:
        print("   asked:", asked)
    print("   bridged:", session.acks) if session.acks else None
    print("   said:", " / ".join(session.reports))
    return a, session


async def told(*about, **how):
    """``one``, with what it prints kept apart, and the templates the mind has chosen."""
    chosen, handle = [], actions.Answer.run

    async def run(self):
        try:
            await handle(self)
        finally:
            chosen.extend(step.template for step in self.turn.steps)

    out = io.StringIO()
    with mock.patch.object(actions.Answer, "run", run), contextlib.redirect_stdout(out):
        a, session = await asyncio.wait_for(one(*about, **how), 90)
    return a, session, chosen, out.getvalue()


def which(session) -> str:
    """What has come of a wish for the song of issue #170."""
    is_right = lambda t: any(name in f"{t['title']}".lower() for name in RIGHT)  # noqa: E731
    played = [m["track"] for m in session.sent if m.get("type") == "music" and m.get("action") == "play"]
    if played:
        return "played it" if is_right(played[0]) else "played another song"
    if session.questions:
        return "asked, it is among the buttons" if any(name in str(session.questions).lower() for name in RIGHT) else "asked something else"
    return "neither played nor offered it"


def in_order():
    """Every utterance of the issue, with the talk before it."""
    for conversation in (ISSUE_170, LATER_170):
        talk = []
        for heard, answered in conversation:
            yield heard, tuple(talk)
            if answered is not None:
                talk += [("user", heard), *([("assistant", answered)] if answered else [])]


def issue_170(rounds: int) -> None:
    for heard, talk in in_order():
        ends, chosen = Counter(), Counter()
        for _ in range(rounds):
            _, session, templates, out = asyncio.run(told(heard, talk=talk, songs=RealSongs()))
            ends[which(session)] += 1
            chosen[" ".join(templates)] += 1
            print(f"--- {heard}\n{out}", file=sys.stderr)
        print(f"{heard}\n   {dict(ends)}   templates {dict(chosen)}")


def speeches(rounds: int) -> None:
    for heard, name in SPEECH:
        chosen, wrong, took = Counter(), Counter(), []
        for _ in range(rounds):
            begun = time.monotonic()
            a, _, templates, out = asyncio.run(told(heard))
            chosen[" ".join(templates)] += 1
            print(f"--- {heard}\n{out}", file=sys.stderr)
            for audience, at in a.spoken_to:
                took.append(at - begun)
                if audience.names != ([name] if name else []) or not audience.to:
                    wrong[f"{audience.to} / {audience.occasion} / {audience.names}"] += 1
        print(f"{chosen['speech']}/{rounds} {heard}   {dict(chosen)}" + (f"   understood after {statistics.median(took):.2f} s" if took else "") + (f"   otherwise: {dict(wrong)}" if wrong else ""))
    for heard, wanted in NO_SPEECH:
        chosen = Counter(" ".join(asyncio.run(told(heard))[2]) for _ in range(rounds))
        print(f"{sum(n for name, n in chosen.items() if name in wanted.split())}/{rounds} {heard}   {dict(chosen)}")


def everyday(rounds: int) -> None:
    took, right = [], 0
    for heard, wanted, playing, talk in EVERYDAY:
        chosen, own = Counter(), []
        for _ in range(rounds):
            _, session, templates, out = asyncio.run(told(heard, playing, talk=talk, songs=RealSongs()))
            chosen[" ".join(templates)] += 1
            own += [session.took] if session.took else []
            print(f"--- {heard}\n{out}", file=sys.stderr)
        good = sum(n for name, n in chosen.items() if name in wanted.split())
        right += good
        took += own
        print(f"{good}/{rounds} {heard}   {dict(chosen)}" + (f"   {statistics.median(own):.2f} s" if own else ""))
    print(f"{right} of {rounds * len(EVERYDAY)} right; first word: median {statistics.median(took):.2f} s of {len(took)}")


if __name__ == "__main__":
    what = sys.argv.pop(1) if sys.argv[1:2] in (["misheard"], ["speech"], ["everyday"]) else ""
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    with tempfile.TemporaryDirectory() as folder, mock.patch.object(actions, "STATE_FILE", Path(folder) / "state.json"):
        if what:
            {"misheard": issue_170, "speech": speeches, "everyday": everyday}[what](rounds)
        else:
            for sentence in sys.argv[2:] or SENTENCES:
                for _ in range(rounds):
                    print(sentence)
                    asyncio.run(asyncio.wait_for(one(sentence), 60))
