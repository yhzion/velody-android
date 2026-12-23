"""Replays utterances through the answer path with the real mind model; everything else is played.

    python3 backend/tests/real_mind.py [rounds]          the sentences that went wrong on 2026-12-23
    python3 backend/tests/real_mind.py 3 "음악 끄고 ..."    others

Prints what the mind wrote, what was done and what was said. Not part of the suite: it needs the model.
"""

import asyncio
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import tempfile

import actions
import roles
from test_actions import HOME, SNOW, FakeDevLoop, FakeMemory, FakeMusic, FakeRoles, FakeSession, FakeStage, FakeWeather

SENTENCES = (
    "음악 끄고 빌드 탭에 테스트 돌리라고 해", "노래 하나 지어 주고 화면도 치워 줘", "커피 좋아하는 거 기억하고 음악 꺼 줘",
    "오늘 날씨 알려주고 신나는 노래 틀어줘", "업데이트 벌써 했어", "관리자가 서버를 재시작하라고 했대", "한 번에 하나씩 객관식으로 물어봐줄래?",
    "십 분 뒤에 알람 맞춰 줘", "내 차 번호 끝자리 사칠이일인 거 기억해 줘", "이거 해 줘", "스노우맨 틀어 줘", "스노우맨 딱 그 한 곡만 틀어 줘",
)


class Real(FakeRoles):
    """The mind is real; the helpers (songs, titles) are played."""

    def stream_role(self, role, messages, max_tokens=600, thinks=False, served=None):
        written = ""
        for piece in roles.stream_role(role, messages, max_tokens, thinks=thinks, served=served):
            written += piece
            yield piece
        print("   mind:", " ".join(written.split()))


async def one(text, music_playing=False, working=()):
    done = []
    agent = SimpleNamespace(ask=lambda prompt, limit: done.append("agent: " + prompt.rsplit("보스의 부탁(음성): ", 1)[1].split("\n")[0]) or {"ok": False})
    a = actions.Actions(SimpleNamespace(memory=FakeMemory()), roles=Real(songs=SNOW, named="스노우맨" in text), weather=FakeWeather(), stage=FakeStage({"web": "자료"}), music=FakeMusic(),
                        agent=agent, devloop=FakeDevLoop())
    a.watch_dev = lambda device: None
    session = FakeSession(HOME)
    session.actions, session.held, session.music_playing = a, True, music_playing
    a.phones["fold"] = session
    session.transcript = [("user", text)]
    await a.on_user_text(session, text)
    await asyncio.sleep(0.3)
    print("   done:", done + [m.get("action") or m["type"] for m in session.sent] + [f"remembered: {r[0][1]}" for r in a.deps.memory.recorded]
          + [item[0] for item in a.stage.sent if item[0] == "clear"] + (["song"] if a._songs_due else []))
    print("   bridged:", session.acks) if session.acks else None
    print("   said:", " / ".join(session.reports))


if __name__ == "__main__":
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    with tempfile.TemporaryDirectory() as folder, mock.patch.object(actions, "STATE_FILE", Path(folder) / "state.json"):
        for sentence in sys.argv[2:] or SENTENCES:
            for _ in range(rounds):
                print(sentence)
                asyncio.run(asyncio.wait_for(one(sentence), 60))
