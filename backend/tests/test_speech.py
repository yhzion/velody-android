"""She speaks to people who are there, on a real phone link with the real gateway; Haru, the writer and the search are played."""

import asyncio
import json
import time
import unittest
from types import SimpleNamespace
from unittest import mock

import numpy as np

from test_gateway_faults import FaultCase, tone

import actions
import answer
import speech
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame

ASKED = "오늘 데이터메이커 직원들이 신년을 맞아 모였는데 자기소개랑 힘이 되는 말 좀 해 줘"
WHO = {"names": ["데이터메이커"], "to": "데이터메이커 직원들", "occasion": "신년 모임", "wish": "힘이 되는 말"}
SOURCES = [{"name": "news.kr", "title": "데이터메이커, 장관 표창", "date": "2026-11-19", "text": "데이터메이커가 시냅스로 매출 150억원을 올려 장관 표창을 받았다."}]
SECRET = "보스의 비밀 약속은 병원"
LINES = [{"thought": "사이를 잇는 사람들"}, {"say": "아니 근데 여러분, 시냅스를 만드셨잖아요.", "n": 1, "quote": "시냅스로"},
         {"say": "저는 한 방울이라 사이가 없어요."}, {"say": "올해도 서로 이어 주세요."}]


class TalkingHaru:
    """Says a sentence of her script every six frames."""

    opened, open_now = [], 0
    begins = ["여러분, 새해 복 많이 받으세요. 저는 벨로디예요."]

    def __init__(self):
        self.temperature, self.guidance_scale, self.index, self.closed = 0.7, 1.5, 0, False

    async def open(self, card, ref, speak_first=False):
        TalkingHaru.open_now += 1
        self.first = self.begins[min(len(self.opened), len(self.begins) - 1)] if speak_first else ""
        TalkingHaru.opened.append(card)
        self.talks = speak_first
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", 0)

    async def step(self, frame):
        self.index += 1
        at = self.index % 9
        text = "" if not self.talks or at != 1 else f"{self.first if self.index == 1 else f' 문장 {chr(0xAC00 + self.index)}이에요.'}"
        return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3) if self.talks and 1 <= at < 6 else np.zeros(FRAME_SAMPLES, np.float32), text, self.index)

    async def close(self):
        TalkingHaru.open_now -= not self.closed
        self.closed = True


class SpeechTest(FaultCase):
    async def asyncSetUp(self):
        await super().asyncSetUp()
        TalkingHaru.opened, TalkingHaru.open_now, TalkingHaru.begins = [], 0, ["여러분, 새해 복 많이 받으세요. 저는 벨로디예요."]
        self.deps.haru_factory = TalkingHaru
        self.deps.memory = SimpleNamespace(card_context=lambda *a, **k: SECRET, agent_context=lambda *a: SECRET, recent_transcript=lambda n: SECRET, record=lambda *a: self.kept.append(a),
                                           apply_corrections=lambda text: text, hush=lambda s: None)
        self.kept, self.prompts, self.lines, self.sources, self.searched = [], [], LINES, SOURCES, []
        self.write_s = self.search_s = 0.0

        def stream(role, messages, max_tokens=600, **how):
            if role != "speech":
                yield from self.mind_writes(role, messages, max_tokens, **how)
                return
            self.prompts.append(json.dumps(messages, ensure_ascii=False))
            time.sleep(self.write_s)
            for line in self.lines:
                yield json.dumps(line, ensure_ascii=False) + "\n"

        self.mind_writes = self.actions.roles.stream_role
        self.actions.roles.stream_role = stream

        def search(queries, names):
            self.searched.append(queries)
            time.sleep(self.search_s)
            return self.sources

        async def invented(line, audience):
            return False

        for name, value in (("_sources", search), ("invented", invented), ("FIRST_S", 0.5), ("LATE_S", 6.0), ("_voice", b"")):
            patch = mock.patch.object(speech, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.link = await self.phone()
        self.addAsyncCleanup(self.link.drop)

    async def asks(self, text=ASKED, **who):
        plan = self.actions.roles
        plan.write = lambda messages: [{"template": "speech", "speech": {**WHO, **who}}]
        await self.says(text)

    async def says(self, text):
        """Said, and not touched on a screen that a model wrote."""
        self.session()._spawn(self.session().unheard(text))
        await asyncio.sleep(0)

    def words(self):
        return " ".join(self.link.said())

    async def over(self):
        await self.until(lambda: self.session().speech is not None, 3)
        await self.until(lambda: self.session().speech is None, 12)

    async def test_haru_begins_and_the_written_part_goes_on_at_the_end_of_her_sentence(self):
        await self.asks()
        await self.over()
        said = self.words()
        self.assertTrue(said.startswith("여러분, 새해 복"))
        self.assertTrue(said.endswith("올해도 서로 이어 주세요."), said)
        haru, _, rest = said.partition("아니 근데")
        self.assertTrue(rest and haru.rstrip().endswith("요."), haru)
        self.assertEqual(self.actions.stage.of("speech"), [("fold", "데이터메이커 직원들", "신년 모임")])
        self.assertEqual([text for _, text in self.actions.stage.of("thought")], ["사이를 잇는 사람들"])
        self.assertEqual(TalkingHaru.open_now, 0, "the talk she spoke in is closed")

    async def test_nothing_of_his_is_in_any_prompt_of_it(self):
        session = self.session()
        session.location = {"lat": 36.3, "lon": 127.4}
        session.transcript.append(("user", "김 부장 연봉 얘기는 비밀이야"))
        TalkingHaru.opened.clear()
        await self.asks(occasion="신년 모임", wish=f"{SECRET} 이야기")
        await self.over()
        for prompt in (*self.prompts, *TalkingHaru.opened):
            for private in ("비밀", "병원", "연봉", "부장", "36.3", "127.4", "렉스", "보스에 대해"):
                self.assertNotIn(private, prompt)
        self.assertEqual(len(self.prompts), 1)
        self.assertTrue(all("데이터메이커" in query and "비밀" not in query for query in self.searched[0]))

    async def test_a_sentence_with_something_that_was_not_found_is_left_out(self):
        self.lines = [LINES[1], {"say": "시냅스로 150억을 해내셨잖아요.", "n": 1, "quote": "매출 150억원"}, {"say": "저는 150억 번 충전해도 못 해요."}, {"say": "매출이 900억이나 되시죠.", "n": 1, "quote": "매출 150억원"}, {"say": "Globex 고객도 좋아하잖아요."},
                      {"say": "대통령 표창도 받으셨고요.", "n": 1, "quote": "대통령 표창"}, *LINES[2:]]
        await self.asks()
        await self.over()
        for wrong in ("900", "Globex", "대통령"):
            self.assertNotIn(wrong, self.words())
        self.assertIn("한 방울이라", self.words())
        self.assertIn("150억 번 충전해도", self.words(), "what she has told them she may come back to")

    async def test_a_late_search_is_bridged_and_a_failed_one_leaves_a_speech_without_facts(self):
        self.write_s = 2.6
        self.sources = []
        with mock.patch.object(speech, "_sources", side_effect=OSError("no network")):
            await self.asks()
            await self.over()
        self.assertIn("(none)", self.prompts[0])
        self.assertNotIn("시냅스", self.words(), "it stands nowhere")
        self.assertIn("한 방울이라", self.words())
        self.assertGreater(self.words().count("문장"), 1, "Haru talked on meanwhile")

    async def test_without_a_writer_she_ends_by_herself(self):
        self.lines = []
        await self.asks()
        await self.over()
        self.assertTrue(self.words().endswith(speech.WITHOUT[-1]), self.words())

    async def test_when_the_rest_is_too_late_she_ends_instead_of_falling_silent(self):
        self.write_s = 4.0
        with mock.patch.object(speech, "LATE_S", 1.0):
            begun = time.monotonic()
            await self.asks()
            await self.over()
        self.assertTrue(self.words().endswith(speech.WITHOUT[-1]), self.words())
        self.assertLess(time.monotonic() - begun, 8.0)
        self.assertNotIn("한 방울이라", self.words())

    async def test_when_haru_breaks_off_she_goes_on_until_the_rest_is_there(self):
        self.write_s = 3.0
        real = TalkingHaru.step

        async def step(haru, frame):
            if haru.index > 12:
                raise OSError("gone")
            return await real(haru, frame)
        with mock.patch.object(TalkingHaru, "step", step):
            await self.asks()
            await self.over()
        self.assertTrue(any(joke in self.words() for joke in speech.JOKES), "with the rest of what she had to say: " + self.words())
        self.assertTrue(self.words().endswith("올해도 서로 이어 주세요."), self.words())

    async def test_when_haru_is_away_she_begins_all_the_same(self):
        with mock.patch.object(TalkingHaru, "open", side_effect=OSError("down")):
            await self.asks()
            await self.over()
        self.assertTrue(self.words().startswith("여러분, 새해 복 많이 받으세요! 저는 벨로디예요."))
        self.assertTrue(self.words().endswith("올해도 서로 이어 주세요."))

    async def test_another_beginning_is_thrown_away_before_it_is_heard(self):
        await self.until(lambda: TalkingHaru.opened)
        TalkingHaru.opened.clear()
        TalkingHaru.begins = ["자 이제 눈을 감아 주세요 여러분.", "여러분, 새해 복 많이 받으세요. 저는 벨로디예요."]
        await self.asks()
        await self.over()
        self.assertNotIn("눈을 감아", self.words())
        self.assertTrue(self.words().startswith("여러분, 새해 복"))

    async def test_people_are_greeted_when_she_does_not_do_it_herself(self):
        await self.until(lambda: TalkingHaru.opened)
        TalkingHaru.begins = ["여러분 오늘 아침에 무슨 생각 하셨어요."]
        await self.asks()
        await self.over()
        self.assertTrue(self.words().startswith("여러분, 새해 복 많이 받으세요! 저는 벨로디예요."), self.words())
        self.assertNotIn("무슨 생각 하셨어요", self.words())
        self.assertTrue(self.words().endswith("이어 주세요."), self.words())

    async def test_she_says_who_she_is_though_haru_forgets_it(self):
        await self.until(lambda: TalkingHaru.opened)
        TalkingHaru.begins = ["여러분, 새해 복 많이 받으세요."]
        self.write_s = 8.0
        await self.asks()
        await self.over()
        self.assertEqual(self.words().count("저는 벨로디"), 1, self.words())  # one of her jokes has her name in it as well
        self.assertEqual(self.words().count("복 많이"), 1, self.words())

    async def test_a_greeting_for_another_day_is_no_beginning(self):
        await self.until(lambda: TalkingHaru.opened)
        TalkingHaru.opened.clear()
        TalkingHaru.begins = ["여러분, 새해 복 많이 받으세요.", "생일 정말 축하드려요. 저는 벨로디예요."]
        await self.asks("여기 내 친구 지훈이 생일인데 축하 한마디 해 줘", names=[], to="친구 지훈이", occasion="생일", wish="축하")
        await self.over()
        self.assertTrue(self.words().startswith("생일 정말"), self.words())
        self.assertEqual(self.searched, [], "a private person is not looked up")

    async def test_laughter_and_talk_are_no_request_and_a_stop_ends_it_at_once(self):
        await self.asks()
        await self.until(lambda: self.words())
        self.heard = ["하하하 진짜 웃기다", "내일 날씨 알려 줘", "그만"]
        minds = len(self.actions.roles.minds)
        for n in range(2):
            await self.link.sound(np.concatenate([tone(1.0, 0.3), np.zeros(6 * FRAME_SAMPLES, np.float32)]))
            await self.until(lambda n=n: len(self.heard) == 2 - n)
            self.assertIsNotNone(self.session().speech, "she goes on")
        await self.link.sound(np.concatenate([tone(1.0, 0.3), np.zeros(6 * FRAME_SAMPLES, np.float32)]))
        await self.until(lambda: self.session().speech is None, 3)
        self.assertIsNone(self.session().speech)
        said = self.words()
        await asyncio.sleep(0.5)
        self.assertEqual(self.words(), said, "nothing comes after it")
        self.assertEqual(len(self.actions.roles.minds), minds, "nobody read any of it as a request")

    async def test_she_does_not_answer_him_first(self):
        """In an open talk Haru has heard him, too, and would begin with "알겠어요"."""
        self.heard = [ASKED]
        self.actions.roles.write = lambda messages: [{"template": "speech", "speech": WHO}]
        self.actions.roles.piece_s = 0.05
        session = self.session()
        session.haru.talks, session.haru.first = True, "알겠어요 보스."
        await self.link.sound(np.concatenate([tone(1.0, 0.3), np.zeros(12 * FRAME_SAMPLES, np.float32)]))
        await self.until(lambda: self.words(), 4)
        self.assertTrue(self.words().startswith("여러분"), self.words())
        await self.over()

    async def test_the_orb_ends_it(self):
        await self.asks()
        await self.until(lambda: self.words())
        await self.link.send(type="set_mode", mode="tap", reason="orb_tap")
        await self.until(lambda: self.session().speech is None, 2)
        self.assertIsNone(self.session().speech)

    async def test_her_own_name_in_her_own_voice_does_not_end_it(self):
        talk = speech.Speech.__new__(speech.Speech)
        talk.stopped, talk.said, talk._phone, talk._more, talk._heard_out = "", "여러분 반가워요. 저는 벨로디예요.", None, asyncio.Event(), asyncio.Event()
        self.assertFalse(talk.hears("저는 벨로디예요", whole=True))
        self.assertEqual(talk.stopped, "")
        self.assertTrue(talk.hears("벨로디 지금 몇 시야", whole=True), "that is a request, and is answered")
        self.assertTrue(talk.stopped)

    async def test_a_guest_is_answered_as_one_and_hears_nothing_of_his(self):
        await self.asks()
        await self.over()
        plan = self.actions.roles
        del plan.write
        self.mind(template="chat", say="물방울은 나이를 안 세요.")
        await self.says("몇 살이에요?")
        await self.until(lambda: "나이를 안" in self.words())
        asked = plan.minds[-1]
        self.assertIn("nobody 보스", asked)
        self.assertNotIn(SECRET, asked)
        self.assertNotIn("Where he is", asked)
        self.mind(template="rex_status", say="탭이 세 개 돌아요.")
        plan.refusal = "그건 그분과 저 사이의 일이에요."
        await self.says("이분 무슨 일 하고 있어요?")
        await self.until(lambda: "사이의 일" in self.words())
        self.assertNotIn("탭이 세 개", self.words())

    async def test_a_guest_does_not_hear_his_calendar(self):
        """Neither as an answer of its own, nor as a fact that another answer asks for."""
        looked = []
        self.actions.diary = SimpleNamespace(there=lambda: True, warm=lambda: None, look=lambda when: looked.append(when) or {"days": []})
        with mock.patch.object(actions.means, "reads_company", lambda: True):
            await self.asks()
            await self.over()
            plan = self.actions.roles
            del plan.write
            self.mind(template="schedule", say="세 시에 임원 회의가 있어요.")
            plan.refusal = "그건 그분과 저 사이의 일이에요."
            await self.says("이분 오늘 일정이 뭐예요?")
            await self.until(lambda: "사이의 일" in self.words())
            self.assertNotIn("임원 회의", self.words())
            told = await self.actions.find(self.session(), actions.Turn(heard="이분 오늘 일정이 뭐예요?"), {"tool": "calendar", "args": {"when": "오늘"}})
            self.assertIn("failed", told)
        self.assertEqual(looked, [])

    async def test_he_goes_on_with_his_sentence_and_nothing_was_heard(self):
        session = self.session()
        self.actions.roles.write = lambda messages: [{"template": "speech", "speech": WHO}]
        import handover
        handed = handover.Handed(ASKED, 0.0)

        async def request():
            handed.enter()
            await self.actions.on_user_text(session, handed.text)
        asking = asyncio.create_task(request())
        await asyncio.sleep(0.4)
        self.assertEqual(self.link.said(), [])
        handed.withdraw()
        await asyncio.wait({asking}, timeout=2)
        await asyncio.sleep(0.3)
        self.assertEqual((self.link.said(), self.actions.stage.of("speech")), ([], []))
        self.assertEqual(TalkingHaru.open_now, 0)


class WordsTest(unittest.TestCase):
    def test_only_his_own_words_say_who_is_there(self):
        heard = "오늘 데이타 메이커 직원들이 신년을 맞아 모였는데 인사 좀 해 줘"
        audience = speech.Audience.of({"names": ["데이터메이커", "비밀상사"], "to": "데이터메이커 직원들", "occasion": "신년 모임", "wish": "김 부장 승진 축하"}, heard)
        self.assertEqual((audience.names, audience.to, audience.occasion, audience.wish), (["데이터메이커"], "데이터메이커 직원들", "신년 모임", ""))

    def test_what_code_can_tell_of_a_sentence(self):
        ok = lambda say, **more: speech.faults({"say": say, **more}, SOURCES, "신년")  # noqa: E731
        self.assertEqual(ok("시냅스로 150억을 해내셨잖아요.", n=1, quote="시냅스로 매출 150억원"), "")
        self.assertEqual(ok("새해엔 조금 천천히 걸어요."), "")
        for wrong in ({"say": "직원이 59명이시죠."}, {"say": "찾아보니 대단하시더라고요."}, {"say": "안녕하세요, 저는 벨로디예요."}, {"say": "보스가 좋아하실 거예요."},
                      {"say": "백오십 명이 모이셨네요."}, {"say": "표창을 받으셨죠.", "n": 2, "quote": "장관 표창"}, {"say": "교육부 장관상도 카이스트대학교도 받으셨죠."}):
            self.assertTrue(speech.faults(wrong, SOURCES, "신년"), wrong)

    def test_the_skill_keeps_its_form_and_its_sources_stay_out_of_the_prompt(self):
        whole = speech.SKILL.read_text(encoding="utf-8")
        self.assertLessEqual(len(whole), 6000)
        self.assertNotIn("## Checked", speech.skill())
        self.assertNotRegex(speech.skill(), r"\[\d")
        rows = speech.skill().split("## Expressions")[1].split("## Worn")[0].strip().splitlines()
        self.assertTrue(rows and all(row.count(" | ") == 4 for row in rows))

    def test_the_greeting_is_that_of_the_day(self):
        for words, greeting in ((ASKED, "새해 복 많이"), ("지훈이 생일인데 축하해 줘", "생일 정말"), ("지금 결혼식장인데 인사 좀 해 줘", "두 분 결혼"), ("회의 전에 인사 좀 해 줘", "안녕하세요")):
            self.assertIn(greeting, speech.opening_script(words, [])[0])

    def test_haru_is_got_ready_only_where_she_may_be_wanted(self):
        self.assertTrue(speech.likely(ASKED))
        for other in ("데이터메이커 신년회 인사말 초안 써 줘", "직원들한테 새해 인사 보내 줘", "2027년 데이터메이커에 필요한 인사이트를 알려줘", "안녕 벨로디"):
            self.assertFalse(speech.likely(other), other)


if __name__ == "__main__":
    unittest.main()
