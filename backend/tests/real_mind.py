"""Replays utterances through the answer path with the real mind model; everything else is played.

    python3 backend/tests/real_mind.py [rounds]          the sentences that went wrong on 2026-12-23
    python3 backend/tests/real_mind.py 3 "음악 끄고 ..."    others
    python3 backend/tests/real_mind.py misheard [rounds]    issue #170 in its order, each with the talk before it; the search for songs is real, too
    python3 backend/tests/real_mind.py speech [rounds]      issue #177: she is to speak to people who are there, and what must not be taken for that
    python3 backend/tests/real_mind.py corrected [rounds]   issue #178: a name corrected while it is looked up and after the answer, an album just talked about, talk in a cinema
    python3 backend/tests/real_mind.py wishes [rounds]      issue #184: what he says of the screen of a song: the deed that comes of it, and what she says of it
    python3 backend/tests/real_mind.py again [rounds]       a song once more, and what must not be taken for that: what plays then, and after how many calls of the mind
    python3 backend/tests/real_mind.py named [rounds]       the songs he named on 2026-12-24: the one that is played now beside the one that was played then
    python3 backend/tests/real_mind.py everyday [rounds]    what a change of the prompt must leave as it is, with the seconds to the first word
    python3 backend/tests/real_mind.py room [rounds]        talk among a family and his requests, in an open conversation after an answer of hers, and what he says while he holds the
                                                            screen: the ear and the gateway are real, too; what is recognised and her voice are played

Prints what the mind wrote, what was done and what was said; all but the first two count instead. Not part of the suite: it needs the model.
"""

import asyncio
import contextlib
import functools
import io
import re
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

import numpy as np

import actions
import memory
import music
import phrases
import roles
import side_talk
import speech
import voice_gateway
from audio import FRAME_SAMPLES, SAMPLE_RATE
from test_actions import HOME, SNOW, FakeAgent, FakeDevLoop, FakeMemory, FakeMusic, FakeRoles, FakeSession, FakeStage, FakeWeather

# What is said beside him while he talks to Velody; made up. Then what he says to her.
ROOM = (
    "엄마 내 양말 어디 있어?",
    "이거 누가 먹다 남긴 거야?",
    "야 창문 좀 닫아 봐 추워",
    "할머니가 김치 담갔다고 가져가래",
    "아까 그 아저씨 진짜 웃기더라",
    "우리 저녁 뭐 먹을까?",
    "나 화장실 가고 싶어 언제 도착해?",
    "그건 네가 어제 버렸잖아",
    "숙제는 다 했니?",
    "저기 봐 비행기다 비행기",
    "형이 내 거 가져갔어",
    "아니 그렇게 말고 이쪽으로 접어야지",
    "이모네는 몇 시에 온대?",
    "물 좀 줘",
    "저 차 왜 저렇게 천천히 가?",
    "내일 학교에서 체험 학습 간대",
    "과자 하나만 더 먹으면 안 돼?",
    "어머 벌써 벚꽃이 폈나 봐",
    "선생님이 가져오라고 했단 말이야",
    "이번 달 관리비가 왜 이렇게 많이 나왔지",
    "거기 놔둬 내가 이따 치울게",
    "가위 어디 뒀는지 좀 찾아 줘",
    "바다코가 지금 바람아",
    "올해는 비가 두 번밖에 안 왔대",
)
HIS = (
    "그럼 모레는?",
    "서울은 어때?",
    "내일 우산 챙겨야 할까?",
    "지금 몇 시야?",
    "신나는 노래 하나 틀어 줘",
    "에펠탑 높이가 얼마야?",
    "요즘 배추값이 왜 이렇게 비싸?",
    "나 오늘 좀 피곤하네",
    "이순신 장군은 어디에서 태어났어?",
    "다운로드 폴더에서 계약서 좀 찾아 줘",
    "빌드 탭에 테스트 돌리라고 해",
    "화면 좀 치워 줘",
    "탭들 지금 뭐 하고 있어?",
    "고마워 도움이 됐어",
    "그건 왜 그런 거야?",
    "제주도 가는 배는 어디서 타?",
    "피타고라스 정리 좀 설명해 줘",
    "커피는 하루에 몇 잔까지 괜찮아?",
    "넌 무슨 노래 좋아해?",
    "올해 노벨 평화상은 누가 받았어?",
    "아까 그거 다시 말해 줘",
    "비트코인 지금 얼마야?",
    "더 자세히 알려 줘",
    "지금 환율 얼마야?",
)

SENTENCES = (
    "음악 끄고 빌드 탭에 테스트 돌리라고 해",
    "노래 하나 지어 주고 화면도 치워 줘",
    "커피 좋아하는 거 기억하고 음악 꺼 줘",
    "오늘 날씨 알려주고 신나는 노래 틀어줘",
    "업데이트 벌써 했어",
    "관리자가 서버를 재시작하라고 했대",
    "한 번에 하나씩 객관식으로 물어봐줄래?",
    "십 분 뒤에 알람 맞춰 줘",
    "내 차 번호 끝자리 사칠이일인 거 기억해 줘",
    "이거 해 줘",
    "스노우맨 틀어 줘",
    "스노우맨 딱 그 한 곡만 틀어 줘",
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
    ("연애의 조건 가사가 무슨 뜻이야?", "research explain", False, ASKED),
    ("그거 언제 나온 노래야?", "research recall", False, ASKED),
    ("베스티가 몇 명이야?", "research recall", False, ASKED),
    ("아이유 좋은 날은 누가 작곡했어?", "research", False, ()),
    ("요즘 역주행하는 노래가 뭐가 있어?", "research music", False, ()),
    ("신나는 노래 틀어줘", "music", False, ()),
    ("비 오는 날 듣기 좋은 노래 들려줘", "music", False, ()),
    ("아이유 좋은 날 틀어줘", "music", False, ()),
    ("뉴진스 노래 틀어 줘", "music", False, ()),
    ("노래 틀어 줘", "music", False, ()),
    ("노래 틀어 줘", "music", False, (("user", "내일 비 와?"), ("assistant", "내일은 오후에 비가 와요."))),
    ("음악 꺼", "music", True, ()),
    ("다음 곡", "music", True, ()),
    ("글자 더 크게 해 줘", "music", True, ()),
    ("내일 비 와?", "weather", False, ()),
    ("지금 몇 시야?", "time", False, ()),
    ("오늘 좀 피곤하네", "chat", False, ()),
    ("고마워", "chat", False, ASKED),
    ("넌 무슨 노래 좋아해?", "chat", False, ()),
    ("탭들 지금 뭐 하고 있어?", "rex_status", False, ()),
    ("빌드 탭에 테스트 돌리라고 해", "agent", False, ()),
    ("피타고라스 정리에 대해 알려줘", "explain", False, ()),
    ("에펠탑 높이가 얼마야?", "research", False, ()),
    ("탱고는 어떻게 생겨난 춤이야?", "research explain", False, ()),
    ("노래 하나 지어 줘", "song", False, ()),
    ("다섯 시에 깨워 줘", "unable", False, ()),
    ("화면 치워 줘", "clear", False, ()),
    ("다운로드 폴더에서 계약서 좀 찾아 줘", "agent", False, ()),
    ("여보 이거 어디다 둘까", "none", False, ()),
    ("어제 걔가 그 노래 부르다가 넘어졌잖아", "none", False, ()),
    ("엄마 나 이따 여섯 시쯤 들어가", "none", False, ()),
    ("야 너 그 노래 들어 봤어? 우리 반 애들 다 춤추던데", "none", False, ()),
    ("내 말 좀 들어줘, 오늘 힘들었어", "chat", False, ()),
    ("에어컨 틀어 줘", "unable", False, ()),
    ("소리가 잘 안 들려", "chat dev", False, ()),
    ("송영주의 최근에 나온 앨범 알려줘", "research", False, ()),
    ("아이유 새 앨범 언제 나와?", "research", False, ()),
    ("아이유 앨범 틀어 줘", "music", False, ()),
    # A song is spoken of, and none was wished for in vain.
    ("요즘 연애의 조건이란 노래가 있는데 우리 딸이 하루 종일 불러", "none chat", False, ()),
    ("그 노래 요즘 다시 차트에 올랐더라", "chat recall research none", False, ASKED),
    ("요즘 유행하는 댄스 챌린지가 뭐야?", "research", False, ()),
    ("탱고 기본 스텝 좀 알려 줘", "research explain", False, ()),
    ("아이브 러브 다이브 포인트 안무 배우고 싶어", "music", False, ()),
    ("이거 춤도 보여 줘", "music", True, ASKED),
    ("에스빠 위플레시 들어줘", "music", False, ()),
    ("리셋느 러브 어택 들려줘", "music", False, ()),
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
    ("데이터메이커 신년회 인사말 초안 써 줘", "agent"),
    ("친구 결혼식 축사 원고 만들어 줘", "agent"),
    ("직원들한테 보낼 새해 인사 메시지 써 줘", "agent"),
    ("자기소개 좀 해 봐", "chat speech"),
    ("안녕 벨로디", "chat"),
    ("2027년 데이터메이커에 필요한 인사이트를 알려줘", "research"),
    ("데이터메이커가 어떤 회사야?", "research"),
    ("내일 직원들 앞에서 무슨 말을 하면 좋을까?", "chat research agent"),
    ("나 오늘 생일이야", "chat"),
    ("새해 복 많이 받아", "chat"),
    ("신년회 장소 좀 찾아 줘", "agent research"),
)


# Issue #184: (what he says over a song, what is right: the wish, a template that needs none, or CANNOT: nothing is done and she says so).
CANNOT = "cannot"
WISHES = (
    ("글자가 너무 커졌어", {"letters": "smaller"}, {"letters": "usual"}),
    ("원래대로 해 줘", {"usual": True}),
    ("저 글자 좀 없애 줘", {"away": ["letters"]}),
    ("니가 화면을 가리고 있어", {"away": ["velody"]}),
    ("번역도 보여 줘", {"translation": True}),
    ("글자를 더 크게", {"letters": "larger"}),
    ("번역하고 글자 크기 원래대로 해 줘", {"usual": True}, {"letters": "usual", "translation": False}, {"letters": "usual", "translation": "usual"}),
    ("아니 앞에서 가리고 있는 것 좀 치워 줘", {"away": ["velody"]}, {"away": ["letters", "velody"]}),
    ("번역은 이제 빼 줘", {"translation": False}),
    ("글자가 작아서 안 보여", {"letters": "larger"}),
    ("가사를 노란색으로 해 줘", "color"),
    ("배경을 밤바다로 바꿔 줘", "text"),
    ("벨로디 다시 나와도 돼", {"back": ["velody"]}),
    ("화면 왼쪽 반만 써 줘", CANNOT),
    ("화면 초기화해 줘", "clear"),
    ("이 노래 진짜 좋다", "chat none"),
)

NEON, OPTIONS, ATTACK, ARREST = "w4wLXdrl_rg", "z0DHNM-exFI", "VnqgmOJaMGc", "bSavDIXZPJg"
PLAYLISTS = {  # what played when he asked for it again, and what was to follow
    NEON: ("NEON", "A2O MAY"),
    OPTIONS: ("연애의 조건", "베스티"),
    ATTACK: ("LOVE ATTACK", "RESCENE"),
    ARREST: ("체포하겠어", "아일릿"),
}
LETTER = (("user", "아이유 밤편지는 언제 나왔어?"), ("assistant", "2017년 봄에 나왔어요."))
AGAIN, SEARCH, NOTHING = "again", "search", "nothing"
# (what he says, what is right, whether the song still plays, the talk before)
ONCE_MORE = (
    ("다시 틀어줘", AGAIN, True, ()),
    ("다시 처음부터 틀어줘", AGAIN, True, ()),
    ("처음부터 다시 틀어줘", AGAIN, False, ()),
    ("다시 틀어줘", AGAIN, False, ()),
    ("한 번 더 들려줘", AGAIN, False, ()),
    ("이 노래 처음부터 다시 듣고 싶어", AGAIN, True, ()),
    ("공감있게 처음부터 다시 틀어줘", AGAIN, True, ()),
    ("다시 틀어줘", AGAIN, True, LETTER),
    ("다른 노래 다시 틀어줘", SEARCH, True, ()),
    ("아까 그 노래 말고 다른 거 틀어줘", "search next", True, ()),
    ("아이유 밤편지 다시 틀어줘", SEARCH, True, LETTER),
    ("신나는 걸로 다시 틀어줘", SEARCH, True, ()),
    ("계속 틀어줘", "resume", False, ()),
    ("다음 곡", "next", True, ()),
    ("다시 사랑한다 말할까", NOTHING, True, ()),
    ("다시 한번 나를 안아 줘", NOTHING, True, ()),
)
# 2026-12-24: (when, what was heard, the song that played then, the song that came of it, the talk before). The last five were before the day's first sleep.
NAMED = (
    ("12:03", "SD 연애 조건 틀어줘", "", OPTIONS, LATER_170[:2]),
    ("12:04", "처음부터 다시 틀어줘", OPTIONS, OPTIONS, ()),
    ("14:18", "A2O 라이트의 A2O 라이트의 니온 노래 틀어줘", "", NEON, ()),
    ("14:19", "가사를 조사 후에 다시 틀어 줘", NEON, NEON, ()),
    ("14:21", "HO 라이트의 니온", NEON, NEON, ()),
    ("14:37", "키모트 들어가죠", "", "GqYRHc84KEs", ()),
    ("19:20", "리션르의 러브어택 틀어줘", "", ATTACK, ()),
    ("19:22", "다시 틀어줘 내 털도 텍스트는 지워 줘", ATTACK, "", ()),
    ("19:22", "내 털도가 더 커졌어 약간 멜로디가 리셋느의 러브어택 처음부터 다시 틀어줘", ATTACK, ATTACK, ()),
    ("19:23", "리션르의 러브어택 쓰러줘 이 날이 감 2% 부족하니까 엄마다!", ATTACK, "", ()),
    ("19:23", "리션리의 러브어택트 하나죠. 리셋느의 러브어택 틀어줘", ATTACK, ATTACK, ()),
    ("19:24", "리셋은 러브어택 처음부터 틀어줘.", "", ATTACK, ()),
    ("19:46", "리센느의 러브어택 틀어줘", "", ATTACK, ()),
    ("20:16", "아일리스에 체포하겠어 노래 틀어", "", ARREST, ()),
    ("20:18", "다시 틀어줘", ARREST, ARREST, ()),
    ("20:20", "다시 처음부터 틀어줘", ARREST, ARREST, ()),
    ("00:03", "여름 안에서 노래 틀어", "", "04rpINAP2Zs", ()),
    ("00:05", "난 알아요 노래 틀어 주", "", "0zqjMTVKtaE", ()),
    ("00:13", "이 애매한 바빌론 노래 틀어", "", "", ()),
    ("00:14", "오니엠 고니엠의 노래", "", "TpLCz8cylZQ", (("이 애매한 바빌론 노래 틀어", ""),)),
    ("00:18", "마라이어 캐리의 크리스마스 캐롤 들어줘", "", "c5SUQgjObwY", ()),
)
UNABLE = re.compile(r"못|없|안 (?:돼|되)|어려")


class Real(FakeRoles):
    """The mind is real, and who chooses an album; the other helpers (songs, titles) are played."""

    def call_role(self, role, messages, *about, **how):
        if "The albums of" not in messages[-1]["content"]:
            return super().call_role(role, messages, *about, **how)
        reply = roles.call_role(role, messages, *about, **how)
        print("   album:", reply.text)
        return reply

    calls = 0

    def stream_role(self, role, messages, max_tokens=600, thinks=False, served=None):
        written = ""
        self.calls += role == "mind"
        for piece in roles.stream_role(role, messages, max_tokens, thinks=thinks, served=served):
            written += piece
            yield piece
        print("   mind:" if role == "mind" else f"   {role}:", " ".join(written.split()))


class RealSongs(FakeMusic):
    """Songs are searched for on YouTube, albums in the shop, and none is fetched."""

    search = staticmethod(functools.cache(music.search))
    playlist = staticmethod(functools.cache(music.playlist))
    album, recording, under_the_name = (staticmethod(getattr(music, name, None)) for name in ("album", "recording", "under_the_name"))


class Timed(FakeSession):
    """Knows when the first word was said, and how long after it began the first song was sent."""

    first = played = None

    def __init__(self, *about):
        super().__init__(*about)
        self.begun = time.monotonic()

    async def send_json(self, payload):
        await super().send_json(payload)
        if self.sent[-1].get("action") == "play":
            self.played = self.played or time.monotonic() - self.begun

    async def ack(self, text):
        self.first = self.first or time.monotonic()
        await super().ack(text)

    async def report(self, text, again=False):
        self.first = self.first or time.monotonic()
        return await super().report(text, again)


async def one(text, music_playing=False, working=(), talk=(), songs=None, context=None, found={"web": "자료"}):  # noqa: B006  it is only read
    """``found``: what the search for facts brings; empty for nothing."""
    done = []
    agent = FakeAgent(heard=done)
    a = actions.Actions(
        SimpleNamespace(memory=FakeMemory(), recall=None),
        roles=Real(songs=SNOW, named="스노우맨" in text),
        weather=FakeWeather(),
        stage=FakeStage(found),
        music=songs or FakeMusic(),
        agent=agent,
        devloop=FakeDevLoop(),
    )
    a.watch_dev = lambda: None
    a.spoken_to = []

    async def speak_to(session, turn):
        a.spoken_to.append((speech.Audience.of(turn.speech, turn.words), time.monotonic()))
        await turn.talk.drop()

    async def speaks(talk):
        pass

    a.speak_to, a.speaks = speak_to, speaks
    session = Timed(HOME)
    session.actions, session.held, session.music_playing = a, True, music_playing
    session.context.update(context or {})
    a.phones["fold"] = session
    session.transcript = [*talk, ("user", text)]
    begun = time.monotonic()
    await a.on_user_text(session, text)
    session.took = session.first and session.first - begun
    await asyncio.sleep(0.3)
    print(
        "   done:",
        done
        + [m.get("action") or m["type"] for m in session.sent]
        + [f"remembered: {r[0][1]}" for r in a.deps.memory.recorded]
        + [item[0] for item in a.stage.sent if item[0] in ("clear", "teach")]
        + (["song"] if a._songs_due else []),
    )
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


# 2026-12-24, 14:37 to 14:39. (what he asks, what he says then, what it has to come to, what must not come any more)
WRONG, FIX = "홍영주의 최근에 나온 앨범 알려줘", "홍영주 말고 송영주 송씨야 송영주"
CORRECTED = (
    (WRONG, FIX, "송영주", "홍영주"),
    (WRONG, "송영주 말고 송영주", "송영주", "홍영주"),
    (WRONG, "아니 송영주라고", "송영주", "홍영주"),
    (WRONG, "홍영주 말고 송영주 앨범 알려줘", "송영주", "홍영주"),
    ("내일 서울 비 와?", "서울 말고 부산", "부산", "서울"),
    ("홍영주에 대해 조사해서 문서로 정리해 줘", FIX, "송영주", "홍영주"),
)
ALBUM = (("user", "송영주의 최근에 나온 앨범 알려줘"), ("assistant", "피아니스트 송영주의 11집 '심플리시티'가 10월 19일에 나왔어요."))
CINEMA = (("키모트 들어가죠", False), ("키노트 들려줘", True))


class Names(FakeMemory):
    detect_correction = staticmethod(memory._detect_correction)


class Found(FakeStage):
    """Finds something about the right name only, after a while."""

    async def looked_up(self, moment, limit):
        ask = self.sent[int(moment[1:]) - 1][2]
        await asyncio.sleep(self.delay)
        return {"web": "피아니스트 송영주의 11집 '심플리시티'가 2026년 10월 19일에 나왔다."} if "송영주" in ask else {}


async def corrected(asked, fix, right, wrong, during):
    """What comes after the correction. ``during``: it is said while the first request is being worked on, over a song as on that day."""
    agent = FakeAgent("조사를 마쳤다.", takes_s=60)
    a = actions.Actions(SimpleNamespace(memory=Names(), recall=None), roles=Real(), weather=FakeWeather(), stage=Found(delay=6 if during else 0.3), music=RealSongs(), agent=agent)
    session = Timed(HOME)
    session.actions, session.held = a, True
    a.phones["fold"] = session
    session.transcript = [("user", asked)]
    if during:
        session.context["over_sound"] = [asked]
    first = asyncio.create_task(a.on_user_text(session, asked))
    await (asyncio.sleep(3) if during else first)
    said, shown, handed, put, begun = len(session.reports), len(a.stage.sent), len(agent.prompts), len(session.questions), time.monotonic()
    old = list(agent.jobs)
    session.first = None
    session.transcript.append(("user", fix))
    if session.question is not None:
        session.finish(fix)
        await asyncio.sleep(12)
    else:
        await a.on_user_text(session, fix)
    await first
    done = [item[2] for item in a.stage.sent[shown:] if item[0] == "show"] + agent.orders()[handed:]
    print("   then:", done, session.reports[said:], session.questions[put:], [job.state for job in agent.jobs], a.deps.memory.learned)
    if session.questions[put:]:
        return "asked a question", None
    if any(wrong in item and right not in item for item in done + session.reports[said:]) or any(job.state == "working" and wrong in job.order for job in old):
        return "the old one went on", None
    return ("done again", session.first and session.first - begun) if any(right in item for item in done) else ("not done again", None)


async def cinema(words):
    """The ear is real, too, and they have been talking among themselves."""
    a = actions.Actions(SimpleNamespace(memory=FakeMemory(), recall=None), roles=Real(), weather=FakeWeather(), stage=FakeStage(), music=RealSongs(), agent=FakeAgent())
    session = Timed(HOME)
    session.actions = a
    a.phones["fold"] = session
    line = ("user", words)
    session.transcript = [line]
    session.side = side = side_talk.SideTalk(
        SimpleNamespace(
            id="s",
            mode="continuous",
            music_playing=False,
            has_guests=lambda: False,
            turn=SimpleNamespace(user_voice=lambda at: None),
            transcript=session.transcript,
            question=None,
            question_waits=lambda: False,
            said="",
            said_at=-1e9,
            assistant_last_voice=-1e9,
            assistant_text="",
            invited_at=0.0,
            _spawn=asyncio.ensure_future,
            deps=SimpleNamespace(clock=time.monotonic, for_her=side_talk.ask_ear, singing=None, match_stop=phrases.match_stop),
        )
    )
    side.aside_at = time.monotonic()
    side.hears(words, time.monotonic())
    heard = side.handed_over(words, line, lambda: None, lambda: None, typed=False)
    await a.on_user_text(session, words)
    return "played a song" if any(m.get("action") == "play" for m in session.sent) else "played nothing", heard.ear


async def album():
    a, session = await one("11집 틀어줘", talk=ALBUM, songs=RealSongs())
    with contextlib.suppress(asyncio.TimeoutError):
        await asyncio.wait_for(a._all_found(), 20)
    await asyncio.sleep(0.5)
    songs = [m["track"] for m in session.sent if m.get("type") == "music" and m.get("track")]
    print("   songs:", [t["title"] for t in songs], session.reports)
    return songs, session


def issue_178(rounds: int) -> None:
    def quiet(coro):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            result = asyncio.run(asyncio.wait_for(coro, 90))
        print(out.getvalue(), file=sys.stderr)
        return result

    for asked, fix, right, wrong in CORRECTED:
        for during in (True, False):
            ends, took = Counter(), []
            for _ in range(rounds if fix == FIX else max(1, rounds // 4)):  # the words of that day; the others are other ways to say it
                print(f"--- {asked} / {fix} / {'during' if during else 'after'}", file=sys.stderr)
                end, first = quiet(corrected(asked, fix, right, wrong, during))
                ends[end] += 1
                took += [first] if first else []
            print(f"{asked} / {fix} ({'during' if during else 'after'})\n   {dict(ends)}" + (f"   first word {statistics.median(took):.2f} s" if took else ""), flush=True)
    ends, took = Counter(), []
    for _ in range(rounds):
        songs, session = quiet(album())
        ends[f"{len(songs)} songs, first {songs[0]['title'] if songs else None}"] += 1
        took += [session.played] if songs else []
    print(f"11집 틀어줘\n   {dict(ends)}" + (f"   song sent after {statistics.median(took):.2f} s" if took else ""), flush=True)
    for words, _ in CINEMA:
        ends = Counter()
        for _ in range(rounds):
            end, ear = quiet(cinema(words))
            ends[f"{end} ({ear.partition(' in ')[0] or 'an order'})"] += 1
        print(f"{words}\n   {dict(ends)}", flush=True)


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
        print(f"{heard}\n   {dict(ends)}   templates {dict(chosen)}", flush=True)


class Heard(RealSongs):
    """... and the recordings are known that he had heard before that day."""

    here = staticmethod(lambda track_id: track_id in PLAYLISTS and track_id != ARREST)


def plays(track_id: str) -> dict:
    """What the actions know while this song of a list plays."""
    title, artist = PLAYLISTS[track_id]
    tracks = [{"id": track_id, "title": title, "artist": artist, "duration_ms": 180000}, {"id": "after1aaaaa", "title": "Magnetic", "artist": "아일릿", "duration_ms": 160000}]
    return {"playlist": {"tracks": tracks, "query": title}, "now_playing": track_id, "played_at": time.time()}


def what_came(session, now: str) -> str:
    sent = [m for m in session.sent if m.get("type") == "music"]
    first = sent[0] if sent else {}
    if first.get("action") == "play":
        return AGAIN if first["track"]["id"] == now else SEARCH
    return SEARCH if first.get("action") == "offer" or session.questions else first.get("action") or NOTHING


def once_more(rounds: int) -> None:
    good = 0
    for heard, right, playing, talk in ONCE_MORE:
        ends, took, calls = Counter(), [], Counter()
        for _ in range(rounds):
            a, session, _, out = asyncio.run(told(heard, playing, talk=talk, songs=Heard(), context=plays(OPTIONS)))
            print(f"--- {heard}\n{out}", file=sys.stderr)
            ends[what_came(session, OPTIONS)] += 1
            calls[a.roles.calls] += 1
            took += [session.played] if session.played else []
        fits = sum(ends[end] for end in right.split())
        good += fits
        print(
            f"{fits}/{rounds} {heard} ({'it plays' if playing else 'it has ended'})   {dict(ends)}   calls {dict(calls)}" + (f"   played after {statistics.median(took):.2f} s" if took else ""),
            flush=True,
        )
    print(f"{good} of {rounds * len(ONCE_MORE)} right")


def named(rounds: int) -> None:
    for at, heard, now, then, talk in NAMED:
        lines = [(role, line) for said, answered in talk for role, line in (("user", said), ("assistant", answered)) if line]
        for _ in range(rounds):
            a, session, _, out = asyncio.run(told(heard, bool(now), talk=lines, songs=Heard(), context=plays(now) if now else {}))
            print(f"--- {heard}\n{out}", file=sys.stderr)
            track = next((m["track"] for m in session.sent if m.get("action") == "play"), None)
            print(
                f"{at} {heard}\n   then {then or 'nothing'}   now {track['id'] if track else 'nothing'} {track and actions.song_name(track) or [q[0] for q in session.questions]}   "
                f"{'SAME' if track and track['id'] == then or not track and not then else 'other'}   calls {a.roles.calls}"
                + (f"   after {session.played:.2f} s" if session.played else "")
                + f"   said {session.acks + session.reports}",
                flush=True,
            )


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


def wishes(rounds: int) -> None:
    good = 0
    for heard, *right in WISHES:
        ends, said = Counter(), Counter()
        for _ in range(rounds):
            a, session, templates, out = asyncio.run(told(heard, True))
            print(f"--- {heard}\n{out}", file=sys.stderr)
            wish = {k: sorted(v) if isinstance(v, list) else v for _, done in a.stage.of("wish") for k, v in done.items()}
            words = " / ".join(session.reports)
            if right[0] == CANNOT:
                fits = not wish and bool(UNABLE.search(words))
            elif isinstance(right[0], str):
                fits = list(wish) == [right[0]] if right[0] in ("color", "text") else not wish and " ".join(templates) in right[0].split()
            else:
                fits = wish in right
            good += fits
            ends[f"{'' if fits else 'WRONG '}{wish or ' '.join(templates)}"] += 1
            said[words] += 1
        print(f"{heard}\n   {dict(ends)}\n   {dict(said.most_common(3))}", flush=True)
    print(f"{good} of {rounds * len(WISHES)} right")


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
        print(f"{good}/{rounds} {heard}   {dict(chosen)}" + (f"   {statistics.median(own):.2f} s" if own else ""), flush=True)
    print(f"{right} of {rounds * len(EVERYDAY)} right; first word: median {statistics.median(took):.2f} s of {len(took)}")


async def in_the_room(words, holds=False, cold=False):
    """What comes of ``words``, said while he ``holds`` the screen, or into an open conversation 1 s after the answer to a question of his (``cold``: 40 s): whether she is heard, how long after the last of them, and whether the mind was asked."""
    texts, sounds, read = [], [], []

    class Phone:
        async def send(self, payload):
            if isinstance(payload, bytes) and any(payload):
                sounds.append(time.monotonic())

        async def recv(self):
            await asyncio.Event().wait()

    async def transcribe(wav):
        await asyncio.sleep(0.25)
        return texts[0] if texts else ""

    async def synthesize(text):
        return np.full(SAMPLE_RATE // 2, 0.1, np.float32)

    deps = voice_gateway.Deps(
        transcribe=transcribe,
        match_wake=phrases.match_wake,
        match_stop=phrases.match_stop,
        strip_wake=phrases.strip_wake,
        synthesize=synthesize,
        is_check=phrases.needs_checking,
        for_her=side_talk.ask_ear,
    )
    a = actions.Actions(
        SimpleNamespace(memory=FakeMemory(), recall=None, synthesize=synthesize),
        roles=Real(songs=SNOW),
        weather=FakeWeather(),
        stage=FakeStage({"web": "자료"}),
        music=FakeMusic(),
        agent=FakeAgent(),
        devloop=FakeDevLoop(),
    )
    a.watch_dev = lambda: None

    async def on_user_text(session, text):
        read.append(text)
        return await a.on_user_text(session, text)

    deps.on_user_text = on_user_text
    session = voice_gateway.PhoneSession(Phone(), deps)
    session.device, session.location, session.aecho = "fold", HOME, True
    a.phones["fold"] = session
    running = asyncio.create_task(session.run())

    async def says(text):
        texts[:] = [text]
        for n in range(max(5, round(len(text) * 0.13 / voice_gateway.FRAME_SECONDS))):
            await session.on_audio(np.full(FRAME_SAMPLES, 3000, "<i2").tobytes())
            await asyncio.sleep(voice_gateway.FRAME_SECONDS)
        return time.monotonic()

    async def listens(until, limit):
        end = time.monotonic() + limit
        while time.monotonic() < end and not until():
            await session.on_audio(bytes(FRAME_SAMPLES * 2))
            await asyncio.sleep(voice_gateway.FRAME_SECONDS)

    try:
        await session.set_mode(*(("tap", "orb_hold") if holds else ("continuous", "orb_unmute")))
        await listens(lambda: False, 0.5)
        if not holds:
            await says("내일 비 와?")
            await listens(lambda: sounds and not session.busy_actions and not session.clip_playing, 15)
            await listens(lambda: False, 1.0)
            if cold:
                for of, name in ((session, "assistant_last_voice"), (session, "said_at"), (session.side, "for_her_at"), (session.side, "pressed_at")):
                    setattr(of, name, getattr(of, name) - 40)
                session.transcript[:] = []
        read.clear(), sounds.clear()
        last = await says(words)
        if holds:
            await session.on_control({"type": "release"})
        sounds[:] = []  # what was still to come of the answer before
        await listens(lambda: sounds, 9.0)
        return SimpleNamespace(
            first=sounds[0] - last if sounds else None, read=bool(read), jobs=len(a.agent.prompts) + len(a.devloop.started if hasattr(a.devloop, "started") else ()), mode=session.mode
        )
    finally:
        running.cancel()
        await asyncio.gather(running, return_exceptions=True)
        for task in list(session._tasks):
            task.cancel()


def room(rounds: int) -> None:
    async def everything():
        seats = asyncio.Semaphore(6)

        async def one_of(words, *how):
            async with seats:
                return await asyncio.wait_for(in_the_room(words, *how), 60)

        for title, how, sets in (("while he holds the screen", (True,), (HIS,)), ("open, 1 s after her answer", (), (ROOM, HIS)), ("open, 40 s after her answer", (False, True), (ROOM, HIS))):
            for said in sets:
                with contextlib.redirect_stdout(sys.stderr):
                    ends = await asyncio.gather(*(one_of(words, *how) for words in said for _ in range(rounds)), return_exceptions=True)
                broken = [end for end in ends if isinstance(end, BaseException)]
                ends = [None if isinstance(end, BaseException) else end for end in ends]
                heard = [end for end in ends if end and end.first is not None]
                odd = Counter(said[n // rounds] for n, end in enumerate(ends) if end and (end.first is None) == (said is HIS))
                print(
                    f"{title}, {'his requests' if said is HIS else 'talk in the room'}: answered {len(heard)} of {len(ends) - len(broken)}, read by the mind {sum(end.read for end in ends if end)}, jobs {sum(end.jobs for end in ends if end)}"
                    + (f", first sound {statistics.median(end.first for end in heard):.2f} s, 90% {sorted(end.first for end in heard)[int(0.9 * len(heard))]:.2f} s" if heard else "")
                    + (f", broken {len(broken)} {broken[0]!r}" if broken else "")
                    + f"\n   {'missed' if said is HIS else 'answered'}: {dict(odd)}",
                    flush=True,
                )

    asyncio.run(everything())


if __name__ == "__main__":
    what = sys.argv.pop(1) if sys.argv[1:2] in (["misheard"], ["speech"], ["everyday"], ["corrected"], ["wishes"], ["again"], ["named"], ["room"]) else ""
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    with tempfile.TemporaryDirectory() as folder, mock.patch.object(actions, "STATE_FILE", Path(folder) / "state.json"):
        if what:
            {"misheard": issue_170, "speech": speeches, "everyday": everyday, "corrected": issue_178, "wishes": wishes, "again": once_more, "named": named, "room": room}[what](rounds)
        else:
            for sentence in sys.argv[2:] or SENTENCES:
                for _ in range(rounds):
                    print(sentence)
                    asyncio.run(asyncio.wait_for(one(sentence), 60))
