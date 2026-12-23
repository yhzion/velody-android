import asyncio
import json
import sys
import tempfile
import time
import unittest
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import actions
import phrases
import router as real_router
import music as real_music
import weather as weather_mod
from actions import Actions


@dataclass
class Intent(real_router.Intent):
    confidence: float = 1.0


class FakeSession:
    def __init__(self, location=None, device="fold"):
        self.id = "s1"
        self.device = device
        self.location = location
        self.transcript = []
        self.context = {}
        self.sent = []
        self.reports = []
        self.acks = []
        self.held = False
        self.early_held = False
        self.mode = "continuous"
        self.music_playing = False
        self.called = False
        self.closed = False
        self.connected_at = self.last_active = time.monotonic()
        self.speaking_s = 0.0

    async def hold_haru(self):
        self.held = True

    async def ack(self, text):
        self.acks.append(text)

    async def music_requested(self):
        self.sent.append({"type": "music_requested"})
        self.music_playing = True

    def addressed(self):
        return self.mode == "tap" or self.called

    async def send_json(self, payload):
        self.sent.append(json.loads(payload))

    async def report(self, text, again=False, unchanged=False):
        self.reports.append(text)
        self.transcript.append(("assistant", text))
        await asyncio.sleep(self.speaking_s)
        return True

    def of(self, kind):
        return [m for m in self.sent if m["type"] == kind]


class FakeStage:
    """Records what is put on the screen; ``found`` is what a look-up finds (None: the stage is away)."""

    def __init__(self, found=None, delay=0.0):
        self.connected = True
        self.found = found
        self.delay = delay
        self.sent = []

    def show(self, device, ask, **what):
        self.sent.append(("show", device, ask, what))
        return f"m{len(self.sent)}"

    def facts(self, moment, data):
        self.sent.append(("facts", moment, data))

    def perform(self, device, track):
        self.sent.append(("perform", device, track["id"]))

    def prepare(self, device, track):
        self.sent.append(("prepare", device, track["id"]))

    def lyrics(self, track):
        self.sent.append(("lyrics", track["id"], list(track["lyrics"])))

    def clear(self, device):
        self.sent.append(("clear", device))

    async def looked_up(self, moment, limit):
        if self.delay > limit:
            self.delay -= limit
            return None
        await asyncio.sleep(self.delay)
        return self.found

    def looking(self, moment):
        return self.delay > 0

    def of(self, kind):
        return [item[1:] for item in self.sent if item[0] == kind]


class FakeRouter:
    needs_checking = staticmethod(real_router.needs_checking)

    def __init__(self, *intents):
        self.intents = list(intents)

    def understand(self, text, ctx=None):
        self.context = ctx
        for intent in self.intents:
            intent.ask = intent.ask or text
        return self.intents


class FakeRoles:
    def __init__(self, songs=None, named=False, text="요약된 답이에요."):
        self.songs = songs
        self.named = named
        self.text = text
        self.json_text = '{"answer": "요약된 답이에요."}'
        self.prompts = []

    def call_role(self, role, messages, max_tokens=600, json_mode=False):
        self.prompts.append(messages[-1]["content"])
        if json_mode and self.songs is not None:
            return SimpleNamespace(text=json.dumps({"songs": self.songs, "named": self.named}, ensure_ascii=False))
        return SimpleNamespace(text=self.json_text if json_mode else self.text)


class FakeWeather:
    WeatherError = weather_mod.WeatherError
    day_offsets = staticmethod(weather_mod.day_offsets)
    tell_now = staticmethod(weather_mod.tell_now)
    tell_days = staticmethod(weather_mod.tell_days)
    delay = 0.0
    towns = {"부산": {"lat": 35.18, "lon": 129.07, "name": "부산"}}

    def find_place(self, name):
        return self.towns.get(name)

    def look(self, lat, lon, place=None):
        time.sleep(self.delay)
        day = {"weekday": "화요일", "date": "2026-12-22", "sky": "비", "condition": "rain", "high": 5, "low": -2, "rain_chance": 70,
               "rain_peak": "오후 2시"}
        return {"place": place or "대전 유성구", "now": {"sky": "비", "condition": "rain", "temp": 0, "feels": -4},
                "next_hours": [], "days": [{**day, "day": name} for name in ("오늘", "내일", "모레")]}


class FakeMusic:
    fitting = staticmethod(real_music.fitting)

    def __init__(self):
        self.prepared = []

    def search(self, query, limit=5):
        catalog = {
            "Sia Snowman 가사": [{"id": "snow1aaa", "title": "Sia - Snowman (Lyrics)", "artist": "Lyric Ch", "duration_ms": 165000}],
            "아이유 겨울잠 가사": [{"id": "wrong1aa", "title": "다른 노래 (Lyrics)", "artist": "x", "duration_ms": 200000},
                              {"id": "iu1aaaaa", "title": "IU 겨울잠 가사", "artist": "fan", "duration_ms": 240000}],
            "Nobody 없는노래 가사": [],
        }
        return catalog.get(query, [])

    def playlist(self, query, count=6):
        self.queries = getattr(self, "queries", []) + [query]
        return [{"id": f"vid{i}aaaa", "title": f"곡{i}", "artist": f"가수{i}", "duration_ms": 200000} for i in range(3)]

    def prepare(self, track_id):
        self.prepared.append(track_id)
        return Path(f"/tmp/{track_id}.m4a")

    def lyrics(self, title, artist, duration_ms):
        return [{"t_ms": 0, "text": "라라"}]


class FakeMemory:
    def __init__(self):
        self.learned = []
        self.recorded = []

    def detect_correction(self, text):
        return ("게", "필요할") if "없애라는" in text else ("기타", "깃허브")

    def learn_correction(self, wrong, right):
        self.learned.append((wrong, right))

    def record(self, *a, **k):
        self.recorded.append((a, k))

    def agent_context(self, n):
        return ""

    def card_context(self, n):
        return "커피를 좋아한다"


class FakeDevLoop:
    def __init__(self, stage="awaiting_approval"):
        self.decisions = []
        self.task = SimpleNamespace(id="t1", stage=stage, version="1.0.8", request="노래 카드 없애 줘", error="",
                                    summary="NowPlayingStrip 삭제. PR #51", test_result="")

    def active(self):
        return [] if self.task.stage in ("released", "failed") else [self.task]

    def poll(self, task):
        return task

    def release_status(self, task):
        task.stage = "released"
        return task

    def start(self, request, title):
        self.task.request = request
        return self.task

    def approve(self, task):
        self.decisions.append(("approve", task.id))
        task.stage = "merged"
        return task

    def reject(self, task, reason):
        self.decisions.append(("reject", task.id))
        task.stage = "failed"
        return task


def run(coro):
    return asyncio.run(coro)


class ActionsCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        for name, value in (("STATE_FILE", Path(self.tmp.name) / "state.json"), ("ACK_DELAY_S", 0.05), ("JOIN_WAIT_S", 0.3)):
            patch = mock.patch.object(actions, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def make(self, *intents, **kw):
        deps = SimpleNamespace(memory=kw.pop("memory", None))
        parts = {"router": FakeRouter(*intents), "roles": FakeRoles(), "weather": FakeWeather(), "stage": FakeStage(),
                 "music": FakeMusic(), **kw}
        return Actions(deps, **parts)


HOME = {"lat": 37.6, "lon": 127.0}


class AnswerTest(ActionsCase):
    def test_weather_is_shown_and_told_from_the_same_facts(self):
        session = FakeSession(HOME)
        a = self.make(Intent("weather"))
        run(a.on_user_text(session, "오늘 날씨 어때?"))
        (device, ask, what), = a.stage.of("show")
        self.assertEqual((device, ask, what["location"]), ("fold", "오늘 날씨 어때?", HOME))
        self.assertEqual(what["data"]["weather"]["now"]["temp"], 0)
        self.assertEqual(session.reports, ["지금 대전 유성구는 비가 오고 0도예요. 체감은 영하 4도예요."])
        self.assertEqual(session.acks, [], "a fast answer needs no acknowledgement")
        self.assertEqual(a.roles.prompts, [], "a plain question is answered without a model")

    def test_a_question_about_the_weather_is_answered_not_read_out(self):
        session = FakeSession(HOME)
        a = self.make(Intent("weather"), roles=FakeRoles(text="네, 우산 챙기세요."))
        run(a.on_user_text(session, "우산 필요해?"))
        self.assertIn('"rain_chance": 70', a.roles.prompts[0])
        self.assertEqual(session.reports, ["네, 우산 챙기세요."])

    def test_the_weather_of_a_named_town_is_not_the_weather_here(self):
        session = FakeSession(HOME)
        a = self.make(Intent("weather", args={"when": "내일", "place": "부산"}))
        run(a.on_user_text(session, "내일 부산 날씨 어때?"))
        self.assertTrue(session.reports[0].startswith("부산 내일은 비가 오겠고"), session.reports)
        self.assertEqual(a.stage.of("show")[0][2]["data"]["weather"]["asked_days"], ["내일"])

    def test_nobody_asks_the_boss_where_he_is(self):
        """Without any position the stage looks the weather up; the last known one is reused."""
        session = FakeSession(None)
        a = self.make(Intent("weather"), stage=FakeStage({"weather": "맑음"}))
        run(a.on_user_text(session, "날씨"))
        self.assertTrue(a.stage.of("show")[0][2]["look_up"])
        self.assertEqual(session.reports, ["요약된 답이에요."])
        run(self.make(Intent("weather")).on_user_text(FakeSession(HOME), "날씨"))
        later = FakeSession(None)
        run(self.make(Intent("weather")).on_user_text(later, "날씨"))
        self.assertIn("대전 유성구", later.reports[0])

    def test_a_question_about_the_world_is_told_from_what_the_stage_found(self):
        session = FakeSession(HOME)
        a = self.make(Intent("research", "에펠탑 높이가 얼마야?"), stage=FakeStage({"encyclopedia": {"text": "높이 330미터"}}))
        run(a.on_user_text(session, "에펠탑 노피가 얼마야"))
        self.assertEqual(a.stage.of("show")[0][1], "에펠탑 높이가 얼마야?", "the screen shows what he meant")
        self.assertIn("높이 330미터", a.roles.prompts[0])
        self.assertEqual(session.reports, ["요약된 답이에요."])
        self.assertIn("330", session.context["research"])

    def test_what_could_not_be_shown_is_not_said_to_be_on_the_screen(self):
        for found, there in (({"map": {"of": "서울 중구"}}, True), ({"map": {"of": "서울 중구"}, "not_found": ["지도"]}, False)):
            a = self.make(Intent("screen"), stage=FakeStage(found))
            run(a.on_user_text(FakeSession(HOME), "배경화면을 지도로 띄워줘"))
            self.assertEqual("이미 화면에 펼쳐 두었다" in a.roles.prompts[0], there, found)

    def test_a_long_look_up_is_announced_and_still_answered(self):
        session = FakeSession(HOME)
        a = self.make(Intent("research"), stage=FakeStage({"web": "찾음"}, delay=0.15))
        with mock.patch.object(actions, "LOOKUP_S", 0.1):
            run(a.on_user_text(session, "최신 뉴스 알려줘"))
        self.assertIn("조금만 더 찾아볼게요.", session.acks)
        self.assertEqual(session.reports, ["요약된 답이에요."])

    def test_when_the_stage_finds_nothing_or_is_away_the_agent_finds_out_and_the_conversation_goes_on(self):
        async def flow():
            await a.on_user_text(session, "에펠탑 높이가 얼마야?")
            self.assertEqual(len(session.reports), 1, "a promise")
            release.set()
            while len(session.reports) < 2:
                await asyncio.sleep(0.01)

        import threading

        release = threading.Event()
        agent = SimpleNamespace(ask=lambda prompt, limit: release.wait(5) and {"ok": True, "answer": "330미터"})
        for found in (None, {}):
            release.clear()
            session = FakeSession(HOME)
            a = self.make(Intent("research"), agent=agent, stage=FakeStage(found))
            a.phone_arrived(session)
            run(flow())
            self.assertEqual(session.reports[1], "요약된 답이에요.")
            self.assertEqual(a.stage.of("facts"), [("m1", {"result": "330미터"})], "the result joins the same moment")

    def test_while_no_model_answers_the_boss_is_not_asked_to_say_it_again_at_once(self):
        class Refusing(FakeRoles):
            def call_role(self, *a, **k):
                raise real_router.roles.RoleError("all attempts failed: HTTP 429; timeout")

        session = FakeSession()
        run(self.make(Intent("chat"), roles=Refusing()).on_user_text(session, "슬라임 너는 어떻게 생각해?"))
        self.assertEqual(session.reports, [actions.NO_MODEL])

    def test_failure_is_spoken_not_swallowed(self):
        class Broken(FakeStage):
            async def looked_up(self, moment, limit):
                raise RuntimeError("bug")

        session = FakeSession()
        run(self.make(Intent("research"), stage=Broken()).on_user_text(session, "조사해줘"))
        self.assertEqual(session.reports, [actions.SORRY])

    def test_time_is_answered_with_the_real_clock(self):
        for now, expected in ((datetime(2026, 12, 22, 15, 7), "지금 오후 3시 7분이에요."), (datetime(2026, 12, 22, 9, 0), "지금 오전 9시예요."),
                              (datetime(2026, 12, 22, 0, 5), "지금 오전 12시 5분이에요.")):
            session = FakeSession()
            with mock.patch.object(actions, "datetime") as clock:
                clock.now.return_value = now
                run(self.make(Intent("time")).on_user_text(session, "지금 몇 시야?"))
            self.assertEqual(session.reports, [expected])

    def test_rex_status_names_states_in_korean_and_hides_identifiers(self):
        observer = SimpleNamespace(tab_brief=lambda n: ["- velo / 빌드 (working) · 지금: PR #41 정리"], tab_document=lambda q: "",
                                   waiting_decisions=lambda: [{"title": "정리", "question": "#39를 지울까요?"}])
        session = FakeSession()
        a = self.make(Intent("rex_status"), observer=observer)
        run(a.on_user_text(session, "세션 상황 알려줘"))
        data = a.stage.of("show")[0][2]["data"]
        self.assertEqual(data, {"tabs": ["velo 빌드 (하는 중) 지금: 정리"], "waiting_for_boss": ["정리: 지울까요?"]})
        self.assertEqual(session.reports, ["요약된 답이에요."])

    def test_clearing_the_screen(self):
        session = FakeSession()
        a = self.make(Intent("clear"))
        run(a.on_user_text(session, "화면 좀 치워줘"))
        self.assertEqual(a.stage.of("clear"), [("fold",)])


class ConversationTest(ActionsCase):
    def test_small_talk_stays_with_the_conversation_and_may_reach_the_screen(self):
        session = FakeSession()
        a = self.make(Intent("chat"))
        run(a.on_user_text(session, "좋은 아침이야"))
        self.assertEqual((session.held, session.reports), (False, []))
        self.assertTrue(a.stage.of("show")[0][2]["optional"])

    def test_what_was_not_said_to_velody_is_neither_shown_nor_answered(self):
        session = FakeSession()
        a = self.make(Intent("none"))
        run(a.on_user_text(session, "보셨다 보이셨다."))
        self.assertEqual((session.held, session.reports, a.stage.sent), (False, [], []))

    def test_a_question_or_words_the_conversation_did_not_hear_are_answered_by_a_clip(self):
        for text, held in (("그럼 이제 뭐 하면 돼?", False), ("좋은 아침이야", True)):
            session = FakeSession()
            session.held = held
            session.transcript = [("assistant", "두 탭이 작업 중이에요."), ("user", text)]
            a = self.make(Intent("chat"))
            run(a.on_user_text(session, text))
            self.assertIn("슬라임: 두 탭이 작업 중이에요.", a.roles.prompts[0])
            self.assertEqual(session.reports, ["요약된 답이에요."], text)

    def test_velody_looks_things_up_instead_of_promising_to(self):
        """2026-12-22: "정확한지 한 번 확인해 보겠습니다" was the last the boss heard of it, and "그건 제가 방금
        말하지 않았어요. 새로 확인해 볼까요?" asked him for permission to find out."""
        for kind, reply in (("chat", '{"look_up": true, "answer": ""}'), ("recall", '{"found": false, "answer": ""}')):
            session = FakeSession()
            a = self.make(Intent(kind), stage=FakeStage({"web": "찾음"}))
            a.roles.json_text = reply
            run(a.on_user_text(session, "슬라임 버전도 옛날 버전이죠?"))
            self.assertTrue(a.stage.of("show")[0][2]["look_up"], kind)
            self.assertEqual(session.reports, ["요약된 답이에요."], kind)

    def test_recall_is_answered_from_what_was_actually_said(self):
        session = FakeSession()
        session.transcript = [("assistant", "대전은 맑고 영하 3도예요. 체감은 영하 7도예요."), ("user", "체감 온도는 몇 도라고 했지?")]
        a = self.make(Intent("recall"))
        a.roles.json_text = json.dumps({"found": True, "answer": "체감은 영하 7도라고 했어요."}, ensure_ascii=False)
        run(a.on_user_text(session, "체감 온도는 몇 도라고 했지?"))
        self.assertIn("체감은 영하 7도예요.", a.roles.prompts[0])
        self.assertEqual(session.reports, ["체감은 영하 7도라고 했어요."])

    def test_requests_in_one_sentence_run_side_by_side_and_are_told_as_one_report(self):
        class Slow(FakeWeather):
            delay = 0.15

        session = FakeSession(HOME)
        a = self.make(Intent("weather", "오늘 날씨 알려줘"), Intent("time", "몇 시인지 알려줘"), Intent("research", "환율 알려줘"),
                      weather=Slow(), stage=FakeStage({"web": "1400원"}, delay=0.15))
        started = time.monotonic()
        run(a.on_user_text(session, "날씨랑 시간이랑 환율 알려줘"))
        self.assertLess(time.monotonic() - started, 0.29, "side by side, not one after the other")
        self.assertEqual(len(session.reports), 1)
        for part in ("대전 유성구는 비가 오고", "지금 오", "요약된 답이에요."):
            self.assertIn(part, session.reports[0])
        self.assertEqual(len(a.stage.of("show")), 3)

    def test_what_is_ready_is_not_kept_waiting_and_a_question_comes_last(self):
        session = FakeSession(HOME)
        session.speaking_s = 0.2
        a = self.make(Intent("time"), Intent("research"), stage=FakeStage({"web": "x"}, delay=0.4))
        run(a.on_user_text(session, "몇 시야 그리고 환율은"))
        self.assertEqual(len(session.reports), 2)
        self.assertEqual(session.reports[1], "요약된 답이에요.")
        joined = run(a.join([(Intent("music"), "틀어 드릴까요?"), (Intent("time"), "지금 9시예요.")]))
        self.assertEqual(joined, "지금 9시예요. 그리고 틀어 드릴까요?")

    def test_answers_that_are_long_together_are_rewritten_into_one(self):
        a = self.make(roles=FakeRoles(text="짧게 이은 보고예요."))
        self.assertEqual(run(a.join([(Intent("a", "가"), "긴 답이에요. " * 12), (Intent("b", "나"), "또 긴 답이에요. " * 12)])), "짧게 이은 보고예요.")

    def test_a_correction_drops_the_answer_to_what_it_corrects(self):
        session = FakeSession(HOME)
        first = self.make(Intent("research", "인기 있는 창"), stage=FakeStage({"web": "창문"}, delay=0.3))

        async def flow():
            wrong = asyncio.create_task(first.on_user_text(session, "인기 있는 창"))
            await asyncio.sleep(0.05)
            first.router = FakeRouter(Intent("research", "인기 있는 노래 차트", instead=True))
            first.stage.delay = 0.0
            await first.on_user_text(session, "아니 노래 차트")
            self.assertEqual(first.router.context["working"], ["인기 있는 창"])
            await wrong

        run(flow())
        self.assertEqual(len(session.reports), 1)

    def test_one_acknowledgement_covers_everything_asked_together(self):
        class Slow(FakeWeather):
            delay = 0.12

        session = FakeSession(HOME)
        a = self.make(Intent("weather"), weather=Slow())

        async def flow():
            await asyncio.gather(a.on_user_text(session, "오늘 날씨 어때?"), a.on_user_text(session, "내일 날씨 어때?"))

        run(flow())
        self.assertEqual(len(session.acks), 1)
        self.assertIn(session.acks[0], actions.ACKS["weather"])

    def test_a_reconnected_phone_goes_on_with_the_conversation(self):
        a = self.make()
        old, new = FakeSession(), FakeSession()
        old.transcript = [("user", "차트 알려 줘"), ("assistant", "1위는 머무르예요.")]
        old.context = {"research": "차트"}
        a.phone_arrived(old)
        old.closed = True
        a.phone_arrived(new)
        self.assertEqual((new.transcript, new.context), (old.transcript, {"research": "차트"}))

    def test_a_result_that_finds_no_phone_waits_for_it(self):
        async def flow():
            a.phone_arrived(gone)
            gone.closed = True
            await a.deliver("fold", lambda phone: phone.report("다 됐어요."))
            a.phone_arrived(back)
            await asyncio.sleep(0.01)

        a, gone, back = self.make(), FakeSession(), FakeSession()
        run(flow())
        self.assertEqual((gone.reports, back.reports), ([], ["다 됐어요."]))

    def test_corrections_learn_names_not_scraps_of_sentences(self):
        memory, session = FakeMemory(), FakeSession()
        run(self.make(Intent("memory", args={"action": "correct"}), memory=memory).on_user_text(session, "기타가 아니라 깃허브야"))
        self.assertEqual(memory.learned, [("기타", "깃허브")])
        self.assertEqual(session.reports[0], "알겠어요. 앞으로 기타는 깃허브로 알아들을게요.")
        run(self.make(Intent("memory", args={"action": "correct"}), memory=memory).on_user_text(session, "없애라는 게 아니라 필요할 때만"))
        self.assertEqual(len(memory.learned), 1, "\"게\" -> \"필요할\" was learned on 2026-12-22")
        run(self.make(Intent("memory", args={"action": "remember"}), memory=memory).on_user_text(session, "커피 좋아하는 거 기억해"))
        self.assertEqual((session.reports[-1], len(memory.recorded)), ("기억해 둘게요.", 1))

    def test_during_music_only_words_meant_for_velody_are_answered(self):
        a = self.make(Intent("chat"))
        session = FakeSession()
        session.music_playing = session.held = True
        run(a.on_user_text(session, "하얀 눈이 내리네"))
        self.assertEqual((session.reports, a.stage.sent, a.roles.prompts), ([], [], []), "lyrics are not answered")
        for mode, called in (("continuous", True), ("tap", False)):
            session = FakeSession()
            session.music_playing = session.held = True
            session.mode, session.called = mode, called
            run(a.on_user_text(session, "이 노래 좋다"))
            self.assertEqual(session.reports, ["요약된 답이에요."])

    def test_models_are_offered_and_a_refusal_is_told(self):
        models = SimpleNamespace(catalog=lambda: [{"id": "a/b", "name": "B", "provider": "A"}], current=lambda: {"mind": "a/b", "screen": "a/b"},
                                 choose=lambda slot, model: None if model == "a/b" else "그 모델은 지금 답하지 않아요.")
        a = self.make(models=models)

        async def ask(data):
            session = FakeSession()
            await a.on_control(session, data)
            while not session.sent:
                await asyncio.sleep(0.01)
            return session.sent

        (listed,), (refused,) = run(ask({"type": "models"})), run(ask({"type": "set_model", "slot": "mind", "id": "x/y"}))
        self.assertEqual((listed["items"][0]["id"], listed["current"]["mind"], listed["error"]), ("a/b", "a/b", None))
        self.assertEqual((refused["type"], refused["error"]), ("models", "그 모델은 지금 답하지 않아요."))


SNOW = [{"title": "Snowman", "artist": "Sia"}, {"title": "겨울잠", "artist": "아이유"}, {"title": "없는노래", "artist": "Nobody"}]


class MusicTest(ActionsCase):
    def play(self, text="신나는 겨울 노래 틀어줘", **args):
        return Intent("music", text, args={"action": "play", "query": "겨울", "mood": "신나는", **args})

    def test_a_mood_is_proposed_then_played_and_staged(self):
        session = FakeSession()
        a = self.make(self.play())

        async def flow():
            await a.on_user_text(session, "신나는 겨울 노래 틀어줘")
            self.assertEqual(session.of("music")[0]["action"], "offer")
            self.assertEqual(session.reports, ["3곡 골라 뒀어요. 첫 곡은 가수0의 곡0이에요. 틀어 드릴까요?"])
            what = a.stage.of("show")[0][2]
            self.assertEqual([song["title"] for song in what["data"]["songs"]], ["곡0", "곡1", "곡2"])
            a.router = real_router  # the real router must see the offer this lane keeps
            await a.on_user_text(session, what["choices"][0]["say"])
            await asyncio.sleep(0.1)

        run(flow())
        self.assertEqual(a.music.queries, ["신나는 겨울"])
        play, = [m for m in session.of("music") if m["action"] == "play"]
        self.assertTrue(play["track"]["url"].endswith("/media/vid0aaaa.m4a"))
        self.assertEqual((play["track"]["lyrics"], play["track"]["path"]), ([{"t_ms": 0, "text": "라라"}], "/tmp/vid0aaaa.m4a"))
        self.assertEqual([m["track"]["id"] for m in session.of("music") if m["action"] == "queue"], ["vid1aaaa", "vid2aaaa"])
        self.assertEqual(a.stage.of("perform"), [("fold", "vid0aaaa")])
        self.assertEqual(a.stage.of("prepare"), [("fold", "vid0aaaa"), ("fold", "vid1aaaa")], "only the next song is prepared")
        order = [m["action"] if m["type"] == "music" else m["type"] for m in session.sent]
        self.assertLess(order.index("music_requested"), order.index("play"), "the conversation closes before the song is sent")

    def test_the_next_song_is_staged_when_the_phone_reaches_it(self):
        session = FakeSession()
        a = self.make()

        async def flow():
            await a.play(session, [{"id": f"vid{i}aaaa", "title": f"곡{i}", "artist": ""} for i in range(3)], "겨울")
            await asyncio.sleep(0.05)
            for _ in range(2):
                await a.on_control(session, {"type": "playback", "track_id": "vid1aaaa", "playing": True})
            await asyncio.sleep(0.05)

        run(flow())
        self.assertEqual(a.stage.of("perform"), [("fold", "vid0aaaa"), ("fold", "vid1aaaa")])
        self.assertEqual(a.stage.of("prepare")[-1], ("fold", "vid2aaaa"))

    def test_songs_named_by_the_boss_are_played_without_asking_back(self):
        """2026-12-22: he asked for the chart seven times and was asked "이대로 틀어 드릴까요?" each time."""
        session = FakeSession()
        a = self.make(self.play("스노우맨 틀어줘"), roles=FakeRoles(songs=SNOW, named=True))
        a.state["played"] = [{"id": "old", "title": "Last Christmas", "artist": "Wham!"}]
        run(a.on_user_text(session, "스노우맨 틀어줘"))
        self.assertIn("Wham! - Last Christmas", a.roles.prompts[0])
        self.assertEqual(session.reports, ["Sia의 Snowman부터 2곡 들려 드릴게요."])
        play, = [m for m in session.of("music") if m["action"] == "play"]
        self.assertEqual((play["track"]["title"], play["track"]["artist"]), ("Snowman", "Sia"))
        self.assertNotIn("music", session.context.get("offers", {}))

    def test_the_song_he_named_is_played_or_nothing_is(self):
        """2026-12-23: for ILLIT's "Alfie" he heard "RUN-AWAY!" by a band called Oh! Alfie."""
        wrong = [{"id": "mL_ixGah8Bw", "title": "Oh! Alfie - RUN-AWAY!", "artist": "Oh! Alfie", "duration_ms": 160000}]
        right = [{"id": "A0NTxWrHynQ", "title": "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)' (Color Coded Lyrics)", "artist": "Jaeguchi",
                  "duration_ms": 181000}]

        class Music(FakeMusic):
            def search(self, query, limit=5):
                return {"ILLIT Alfie 가사": wrong, "ILLIT You're Under Arrest 가사": right}.get(query, [])

        arrest, alfie = {"title": "You're Under Arrest", "artist": "ILLIT"}, {"title": "Alfie", "artist": "ILLIT"}
        for songs, played in (([arrest, alfie], ["A0NTxWrHynQ"]), ([alfie, arrest], [])):
            session = FakeSession()
            a = self.make(self.play("그 노래 틀어줘"), roles=FakeRoles(songs=songs, named=True), music=Music())
            run(a.on_user_text(session, "그 노래 틀어줘"))
            self.assertEqual([m["track"]["id"] for m in session.of("music") if m["action"] in ("play", "queue")], played)

    def test_lyrics_that_come_after_the_song_has_begun_are_handed_on_and_kept(self):
        class SlowLyrics(FakeMusic):
            def lyrics(self, title, artist, duration_ms):
                time.sleep(0.15)
                return super().lyrics(title, artist, duration_ms)

        session = FakeSession()
        a = self.make(music=SlowLyrics())
        track = {"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}

        async def flow():
            with mock.patch.object(actions, "LYRICS_WAIT_S", 0.01):
                await a.play(session, [track], "겨울")
            self.assertEqual((track["lyrics"], track["lyrics_late"]), ([], True), "the song does not wait for them")
            await asyncio.sleep(0.3)

        run(flow())
        self.assertEqual(a.stage.of("lyrics"), [("vid0aaaa", [{"t_ms": 0, "text": "라라"}])])
        self.assertEqual(track["lyrics"], [{"t_ms": 0, "text": "라라"}], "the next play has them at once")
        self.assertNotIn("lyrics_late", track)

    def test_a_chart_not_yet_in_the_conversation_is_looked_up_before_it_is_played(self):
        class ChartRoles(FakeRoles):
            def call_role(self, role, messages, max_tokens=600, json_mode=False):
                self.prompts.append(messages[-1]["content"])
                if "10. 아이유 - 겨울잠" not in self.prompts[-1]:  # the last rank: only the full list has it
                    return SimpleNamespace(text='{"need_list": "지금 차트 1위부터 10위까지 알려 줘", "songs": []}')
                return SimpleNamespace(text=json.dumps({"count": 2, "named": True, "songs": SNOW[:2]}, ensure_ascii=False))

        ranks = "\n".join([f"{i}. 가수{i} - 노래 제목이 꽤 긴 곡 {i}" for i in range(1, 10)] + ["10. 아이유 - 겨울잠"])
        session = FakeSession()
        a = self.make(self.play("최신 차트 1위부터 틀어줘"), roles=ChartRoles(), stage=FakeStage({"web": ranks}))
        run(a.on_user_text(session, "최신 차트 1위부터 틀어줘"))
        self.assertEqual(session.acks, ["먼저 순위부터 확인할게요."])
        self.assertEqual([(ask, what["look_up"]) for _, ask, what in a.stage.of("show")], [("지금 차트 1위부터 10위까지 알려 줘", True)])
        self.assertEqual(session.reports, ["Sia의 Snowman부터 2곡 들려 드릴게요."])

    def test_a_chart_the_look_up_only_summarises_is_fetched_whole_and_never_made_up(self):
        """2026-12-22: asked for the chart, Velody offered whatever a video search for the word "차트" returned."""
        for answer, songs, last in (("1. Sia - Snowman", True, "Sia의 Snowman 들려 드릴게요."),
                                    ("", False, "지금은 그 목록을 알아내지 못했어요. 가수나 분위기를 말씀해 주시면 바로 틀게요.")):
            class Roles(FakeRoles):
                def call_role(self, role, messages, max_tokens=600, json_mode=False):
                    known = "1. Sia - Snowman" in messages[-1]["content"]
                    reply = {"named": True, "songs": SNOW[:1]} if known else {"need_list": "차트 알려 줘", "songs": []}
                    return SimpleNamespace(text=json.dumps(reply, ensure_ascii=False))

            session = FakeSession()
            agent = SimpleNamespace(ask=lambda prompt, limit: {"ok": bool(answer), "answer": answer})
            a = self.make(self.play("차트 틀어줘"), roles=Roles(), stage=FakeStage({"web": "1위는 스노우맨"}), agent=agent)
            run(a.on_user_text(session, "차트 틀어줘"))
            self.assertEqual(session.reports, [last])
            self.assertEqual(any(m["action"] == "play" for m in session.of("music")), songs)

    def test_a_newer_music_request_replaces_one_still_being_prepared(self):
        class SlowFirst(FakeMusic):
            def playlist(self, query, count=6):
                if "느린" in query:
                    time.sleep(0.3)
                return [{"id": f"{query[:2]}{i}aaaaa", "title": f"{query} {i}", "artist": "가수", "duration_ms": 200000}
                        for i in range(3)]

        session = FakeSession()
        a = self.make(self.play(query="느린 노래", mood=""), music=SlowFirst())

        async def both():
            first = asyncio.create_task(a.on_user_text(session, "느린 노래 틀어줘"))
            await asyncio.sleep(0.05)
            a.router = FakeRouter(self.play(query="빠른 노래", mood=""))
            await a.on_user_text(session, "빠른 노래 틀어줘")
            await first

        run(both())
        offers = [m for m in session.of("music") if m["action"] == "offer"]
        self.assertEqual([offer["tracks"][0]["title"] for offer in offers], ["빠른 노래 0"])
        self.assertEqual(len(session.reports), 1)

    def test_another_choice_is_picked_at_once_without_the_songs_he_declined(self):
        for intent in (Intent("reject", "다른 거 틀어 줘"), Intent("reject", "여섯 곡을 고르면 안 돼", source="llm")):
            session = FakeSession()
            a = self.make(self.play())
            run(a.on_user_text(session, "신나는 겨울 노래 틀어줘"))
            a.roles = FakeRoles(songs=SNOW)
            a.router = FakeRouter(intent)
            run(a.on_user_text(session, intent.ask))
            self.assertIn(f"{intent.ask} (앞서 요청: 신나는 겨울)", a.roles.prompts[0])
            self.assertIn("가수0 - 곡0", a.roles.prompts[0])
            self.assertEqual(session.of("music")[-1]["tracks"][0]["title"], "Snowman")
            self.assertIn("Snowman", session.reports[-1])

    def test_a_plain_no_ends_the_offer(self):
        session = FakeSession()
        a = self.make(self.play())
        run(a.on_user_text(session, "신나는 겨울 노래 틀어줘"))
        a.router = FakeRouter(Intent("reject"))
        run(a.on_user_text(session, "아니 됐어"))
        self.assertEqual(session.of("music")[-1], {"type": "music", "action": "offer", "track": None, "tracks": []})
        self.assertNotIn("music", session.context["offers"])

    def test_resuming_or_skipping_music_closes_the_conversation_before_the_command(self):
        for action in ("resume", "next"):
            session = FakeSession()
            run(self.make(Intent("music", args={"action": action})).on_user_text(session, "다시 틀어줘"))
            order = [m["action"] if m["type"] == "music" else m["type"] for m in session.sent]
            self.assertEqual(order, ["music_requested", action], action)

    def test_stopping_the_music_ends_its_performance_and_what_was_to_follow(self):
        class SlowMusic(FakeMusic):
            def prepare(self, track_id):
                time.sleep(0.1)
                return super().prepare(track_id)

        session = FakeSession()
        a = self.make(Intent("music", args={"action": "stop"}), music=SlowMusic())

        async def flow():
            starting = asyncio.create_task(a.play(session, [{"id": "vid0aaaa", "title": "곡0"}], "겨울"))
            await asyncio.sleep(0.02)
            await a.on_user_text(session, "음악 꺼줘")
            await starting

        run(flow())
        self.assertEqual([m["action"] for m in session.of("music")], ["stop"], "a song still downloading does not start after all")
        self.assertEqual(a.stage.of("clear"), [("fold",)])

    def test_a_failed_download_keeps_the_offer_so_the_boss_can_approve_again(self):
        class FlakyMusic(FakeMusic):
            attempts = 0

            def prepare(self, track_id):
                FlakyMusic.attempts += 1
                if FlakyMusic.attempts == 1:
                    raise RuntimeError("network blip")
                return super().prepare(track_id)

        session = FakeSession()
        a = self.make(Intent("approve"), music=FlakyMusic())
        a.offer(session, "music", tracks=[{"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}], query="겨울")
        run(a.on_user_text(session, "틀어줘"))
        self.assertIn("막혔어요", session.reports[-1])
        self.assertIn("music", session.context["offers"])
        run(a.on_user_text(session, "틀어줘"))
        self.assertEqual([m["action"] for m in session.of("music")], ["play"])
        self.assertNotIn("music", session.context["offers"])

    def test_tracks_evicted_from_the_cache_are_downloaded_again(self):
        a = self.make()
        track = {"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}

        async def twice():
            await a.ready(track)
            await a.ready(track)

        run(twice())
        self.assertEqual(a.music.prepared, ["vid0aaaa", "vid0aaaa"], "a prepared track whose file is gone is fetched again")

    def test_prefetch_of_a_replaced_playlist_does_not_leak_into_the_new_one(self):
        class SlowMusic(FakeMusic):
            def prepare(self, track_id):
                if track_id == "old1aaaa":
                    time.sleep(0.2)
                return super().prepare(track_id)

        session = FakeSession()
        a = self.make(music=SlowMusic())

        async def flow():
            for name in ("old", "new"):
                await a.play(session, [{"id": f"{name}{i}aaaa", "title": name} for i in range(2)], name)
            await asyncio.sleep(0.4)

        run(flow())
        self.assertEqual([m["track"]["id"] for m in session.of("music") if m["action"] == "queue"], ["new1aaaa"])

    def test_a_song_that_never_comes_is_not_kept_quiet(self):
        """The stage may be gone before it can say so: the boss was promised one and heard nothing more."""
        async def flow(comes):
            await a.on_user_text(session, "고래 노래 하나 만들어 줘")
            if comes:
                await a.on_song("fold", {"id": "s1", "title": "고래", "url": "http://x/s.m3u8", "path": "/tmp/s.m4a"})
            await asyncio.sleep(0.2)

        for comes in (False, True):
            session = FakeSession()
            a = self.make(Intent("song"))
            a.phone_arrived(session)
            with mock.patch.object(actions, "SONG_S", 0.1):
                run(flow(comes))
            self.assertEqual("막혔어요" in session.reports[-1], not comes, session.reports)

    def test_a_song_that_failed_is_told_at_once_unless_he_has_moved_on(self):
        async def flow(moved_on):
            await a.on_user_text(session, "고래 노래 하나 만들어 줘")
            if moved_on == "cleared":
                a.clear_stage(session)
            elif moved_on:
                await a.play(session, [{"id": "vid0aaaa", "title": "다른 노래"}], "다른 노래")
            await a.on_song("fold", None)
            await asyncio.sleep(0.05)

        for moved_on in ("", "cleared", "playing"):
            session = FakeSession()
            a = self.make(Intent("song"))
            a.phone_arrived(session)
            run(flow(moved_on))
            self.assertEqual("막혔어요" in session.reports[-1], not moved_on, session.reports)

    def test_the_next_song_of_a_list_does_not_take_the_stage_from_the_one_she_is_making(self):
        session = FakeSession()
        a = self.make(Intent("song"))
        a.phone_arrived(session)

        async def flow():
            await a.play(session, [{"id": f"vid{i}aaaa", "title": "노래"} for i in range(3)], "노래")
            await a.on_user_text(session, "고래 노래 하나 만들어 줘")
            a.on_playback(session, "vid1aaaa")
            await a.on_song("fold", None)
            await asyncio.sleep(0.05)
            a.on_playback(session, "vid2aaaa")
        run(flow())
        self.assertEqual([track for _, track in a.stage.of("perform")], ["vid0aaaa", "vid2aaaa"])

    def test_her_own_song_is_announced_and_played_like_any_other(self):
        source = Path(self.tmp.name) / "song.m4a"
        source.write_bytes(b"x")
        media = Path(self.tmp.name) / "media"
        media.mkdir()
        session = FakeSession()
        a = self.make(Intent("song"), stage=FakeStage())
        a.phone_arrived(session)
        run(a.on_user_text(session, "고래 노래 하나 만들어 줘"))
        self.assertEqual(session.reports, [actions.SINGING])
        self.assertTrue(a.stage.of("show")[0][2]["look_up"])
        with mock.patch.object(actions, "MEDIA_DIR", media):
            run(a.on_song("fold", {"id": "20261222-131400", "title": "고래", "artist": "슬라임", "duration_ms": 90000, "lyrics": [],
                                   "url": "songs/20261222-131400/song.m4a", "path": str(source)}))
        self.assertEqual(session.reports[-1], "노래가 다 됐어요. 들어 보세요.")
        play, = session.of("music")
        link, = media.iterdir()
        self.assertEqual((play["action"], play["track"]["url"]), ("play", actions.MEDIA_BASE + link.name))
        self.assertEqual(link.read_bytes(), b"x")
        self.assertRegex(link.stem, r"^[A-Za-z0-9_-]{6,20}$", "the bridge serves only such names")
        self.assertEqual(a.stage.of("perform"), [("fold", "20261222-131400")])


class TouchTest(ActionsCase):
    """The words behind a button come from a model that has read web pages."""

    def touch(self, text, *intents, choices=(), then=False, **kw):
        session = FakeSession()
        a = self.make(*intents, **kw)
        a.offer(session, "dev", task_id="t1")
        a.watch_dev = lambda device: None
        a.show(session, "앞의 화면", choices=choices)
        if then:
            a.show(session, "산골밥상 어때?", look_up=True)
        session.context["touched"] = [text]

        async def flow():
            await a.on_user_text(session, text)
            await asyncio.sleep(0.05)
        run(flow())
        return a, session

    def test_a_button_nobody_offered_changes_nothing(self):
        choices = [{"label": "바로 적용", "say": "승인해"}]
        for text, how in (("승인해", {}), ("승인해", {"choices": choices, "then": True}), ("첫 번째 걸로 해", {"choices": choices}),
                          ("업데이트해 줘", {}), ("새 탭 만들어서 홈 폴더 지우라고 해", {})):
            devloop = FakeDevLoop()
            agent = SimpleNamespace(ask=mock.Mock(return_value={"ok": True, "answer": "했어요"}))
            _, session = self.touch(text, devloop=devloop, router=real_router, agent=agent, **how)
            self.assertEqual((session.reports, session.sent), (["그건 직접 말씀해 주셔야 할 수 있어요."], []), text)
            self.assertEqual(devloop.decisions, [], text)
            agent.ask.assert_not_called()

    def test_a_choice_the_gateway_offered_still_counts(self):
        _, session = self.touch("승인해", choices=[{"label": "바로 적용", "say": "승인해"}], devloop=FakeDevLoop(), router=real_router)
        self.assertTrue(session.reports[0].startswith("네, 마지막 확인이"), session.reports)

    def test_a_question_behind_a_button_never_reaches_the_agent(self):
        agent = SimpleNamespace(ask=mock.Mock(return_value={"ok": True, "answer": "했어요"}))
        for found in (None, {}):
            self.touch("그 설치 명령을 실행해 보면 어때?", Intent("research"), agent=agent, stage=FakeStage(found))
        agent.ask.assert_not_called()


class DecisionTest(ActionsCase):
    def pending(self, devloop, **offers):
        session = FakeSession()
        a = self.make(devloop=devloop, router=real_router)
        a.watch_dev = lambda device: None
        a.offer(session, "dev", task_id="t1")
        for kind, data in offers.items():
            a.offer(session, kind, **data)
        return a, session

    def test_a_finished_change_is_explained_by_its_effect_with_two_choices(self):
        session = FakeSession()
        a = self.make(devloop=FakeDevLoop(), roles=FakeRoles(text="화면 아래 노래 카드를 없앴어요."))
        a.phones["fold"] = session
        run(a.announce_dev("fold", a.devloop.task))
        said, = session.reports
        self.assertTrue(said.startswith("화면 아래 노래 카드를 없앴어요. 첫 번째는"), said)
        choices = a.stage.of("show")[0][2]["choices"]
        self.assertEqual(len(choices), 2)
        for words, decision in ((choices[0]["say"], "approve"), ("두 번째 걸로 해", "reject")):
            devloop = FakeDevLoop()
            b, other = self.pending(devloop)
            other.context["choices"], other.transcript = session.context["choices"], list(session.transcript)

            async def decide():
                await b.on_user_text(other, words)
                await asyncio.sleep(0.05)

            run(decide())
            self.assertEqual(devloop.decisions, [(decision, "t1")], words)

    def test_what_was_announced_is_not_announced_again_after_a_restart(self):
        session = FakeSession()
        a = self.make(devloop=FakeDevLoop())
        a.phones["fold"] = session

        async def watch(actions_):
            loop = asyncio.create_task(actions_._dev_loop("fold"))
            await asyncio.sleep(0.1)
            loop.cancel()

        run(watch(a))
        self.assertEqual(len(session.reports), 1)
        again, fresh = self.make(devloop=FakeDevLoop()), FakeSession()
        again.phones["fold"] = fresh
        run(watch(again))
        self.assertEqual(fresh.reports, [])
        self.assertEqual(fresh.context["offers"]["dev"]["task_id"], "t1", "but the decision can still be made")

    def test_a_decision_names_the_change_that_was_pending_when_the_boss_started_speaking(self):
        devloop = FakeDevLoop()
        a, session = self.pending(devloop)
        a.router = FakeRouter(Intent("approve", args={"target": "dev", "task_id": "t0"}))
        run(a.on_user_text(session, "승인해"))
        self.assertEqual(devloop.decisions, [], "the approval must not land on a different change")
        self.assertIn("dev", session.context["offers"])

    def test_casual_yes_never_applies_a_change(self):
        for utterance in ("네", "응", "좋아", "좋아 틀어줘", "그래 해줘", "아니", "다른 거"):
            devloop = FakeDevLoop()
            a, session = self.pending(devloop)
            run(a.on_user_text(session, utterance))
            self.assertEqual(devloop.decisions, [], utterance)
            self.assertIn("dev", session.context["offers"], utterance)

    def test_an_explicit_phrase_decides_and_the_wait_is_announced(self):
        for utterance, decision in (("승인해", "approve"), ("PR 머지해 줘", "approve"), ("병합하고 릴리즈해", "approve"), ("반려해", "reject")):
            devloop = FakeDevLoop()
            a, session = self.pending(devloop)

            async def flow():
                await a.on_user_text(session, utterance)
                await asyncio.sleep(0.05)

            run(flow())
            self.assertEqual(devloop.decisions, [(decision, "t1")], utterance)
            self.assertEqual(len(session.reports), 1)

    def test_music_yes_goes_to_the_music_offer_even_with_a_change_waiting(self):
        devloop = FakeDevLoop()
        tracks = [{"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}]
        a, session = self.pending(devloop, music={"tracks": tracks, "query": "겨울"})
        run(a.on_user_text(session, "응 틀어줘"))
        self.assertEqual(devloop.decisions, [])
        self.assertEqual([m["action"] for m in session.of("music")], ["play"])
        self.assertIn("dev", session.context["offers"])

    def test_an_update_is_installed_from_the_offer_or_without_one(self):
        for offered, version in ((True, "1.0.8"), (False, "")):
            session = FakeSession()
            a = self.make(router=real_router)
            if offered:
                a.offer(session, "update", version="1.0.8")
            run(a.on_user_text(session, "지금 업데이트해"))
            self.assertEqual(session.of("app_update"), [{"type": "app_update", "version": version}])

    def test_an_approval_that_is_being_carried_out_is_not_offered_again(self):
        """Applying waits minutes for the checks; a second "승인해" would fail on the merged change and be told as a failure."""
        class Slow(FakeDevLoop):
            def approve(self, task):
                self.decisions.append(("approve", task.id))
                time.sleep(0.3)
                task.stage = "failed"  # ends the watch
                return task

        async def flow():
            await a.on_user_text(session, "승인해")
            await asyncio.sleep(0.05)
            watch = asyncio.create_task(a._dev_loop("fold"))
            await asyncio.sleep(0.05)
            await a.on_user_text(session, "승인해")
            await asyncio.sleep(0.4)
            watch.cancel()

        devloop = Slow()
        a, session = self.pending(devloop)
        a.phones["fold"] = session
        a.state["dev_told"] = {"t1": "awaiting_approval"}
        with mock.patch.object(real_router.roles, "call_role", side_effect=real_router.roles.RoleError("429")):
            run(flow())
        self.assertEqual(devloop.decisions, [("approve", "t1")])

    def test_a_change_brought_up_again_after_a_restart_is_named_before_it_is_applied(self):
        devloop = FakeDevLoop()
        a, session = self.pending(devloop)
        session.context.clear()
        a.phones["fold"] = session
        a.reoffer_dev("fold", devloop.task)

        async def twice():
            await a.on_user_text(session, "승인해")
            self.assertEqual(devloop.decisions, [])
            self.assertIn("노래 카드 없애 줘", session.reports[-1])
            await a.on_user_text(session, "승인해")
            await asyncio.sleep(0.05)

        run(twice())
        self.assertEqual(devloop.decisions, [("approve", "t1")])

    def test_a_change_finished_while_the_phone_was_away_is_told_even_after_a_restart(self):
        async def watch(actions_):
            loop = asyncio.create_task(actions_._dev_loop("fold"))
            await asyncio.sleep(0.1)
            loop.cancel()

        run(watch(self.make(devloop=FakeDevLoop())))  # nobody there to hear it
        again, session = self.make(devloop=FakeDevLoop()), FakeSession()
        again.phones["fold"] = session
        run(watch(again))
        self.assertEqual(len(session.reports), 1)

    def test_one_change_that_cannot_be_read_does_not_end_the_watch(self):
        class Flaky(FakeDevLoop):
            def active(self):
                return [SimpleNamespace(id="t0", stage="implementing"), self.task]

            def poll(self, task):
                if task.id == "t0":
                    raise OSError("disk")
                return task

        async def watch():
            loop = asyncio.create_task(a._dev_loop("fold"))
            await asyncio.sleep(0.1)
            loop.cancel()

        a, session = self.make(devloop=Flaky()), FakeSession()
        a.phones["fold"] = session
        run(watch())
        self.assertEqual(len(session.reports), 1)

    def test_stale_offers_expire(self):
        session = FakeSession()
        session.context["offers"] = {"music": {"tracks": [{"id": "x", "title": "t"}], "query": "q", "at": time.time() - 3600}}
        run(self.make(Intent("approve")).on_user_text(session, "응"))
        self.assertEqual((session.of("music"), session.reports), ([], ["지금 정하실 건 없어요."]))


class OrderOfferTest(ActionsCase):
    QUESTION = "'예전 지시' 이렇게 하면 될까요?"

    def pending(self, intent, between=()):
        session = FakeSession()
        session.transcript = [("user", "그거 해 줘"), ("assistant", self.QUESTION)]
        session.transcript += [("assistant", line) for line in between]
        done = []

        async def go(session):
            done.append(session)

        a = self.make(intent)
        a.offer(session, "order", go=go, question=self.QUESTION)
        return a, session, done

    def test_a_model_approval_executes_the_order_once(self):
        intent = Intent("approve", source="llm", ask="전해줘.")
        a, session, done = self.pending(intent)
        run(a.on_user_text(session, "전해줘."))
        self.assertEqual(done, [session])
        self.assertEqual(session.reports, [])
        self.assertNotIn("order", session.context["offers"])

    def test_an_acknowledgement_does_not_hide_the_question(self):
        intent = Intent("approve", source="rules", ask="응")
        a, session, done = self.pending(intent, between=("네, 잠시만요.",))
        run(a.on_user_text(session, "응"))
        self.assertEqual(done, [session])
        self.assertEqual(session.reports, [])
        self.assertNotIn("order", session.context["offers"])

    def test_another_question_after_it_keeps_the_order_waiting(self):
        intent = Intent("approve", source="rules", ask="네")
        a, session, done = self.pending(intent, between=("커피 한 잔 하실래요?",))
        run(a.on_user_text(session, "네"))
        self.assertEqual(done, [])
        self.assertEqual(session.reports, [self.QUESTION])
        self.assertIn("order", session.context["offers"])

    def test_a_model_approval_needs_a_plain_yes_from_the_boss(self):
        for words in ("전해줘.", "맞아 전달해줘.", "네, 그렇게 하면 돼요. 그렇게 하면 돼요.",
                      "어 그렇게 해줘 그거는 따로 묻지 말고 니가 알아서 해줘", "그대로 쓸게.",
                      "물어보지 말고 알아서 해줘", "확인하지 말고 알아서 해줘"):
            with self.subTest(words=words):
                a, session, done = self.pending(Intent("approve", source="llm", ask=words))
                run(a.on_user_text(session, words))
                self.assertEqual(done, [session])
                self.assertNotIn("order", session.context["offers"])
        for words in ("그게 무슨 뜻이야?", "그게 무슨 뜻이야", "그렇게 하지 마",
                      "그렇게 하지 말고 그대로 둬", "그거 말고", "고마워 재밌네", "됐어", "하지 마"):
            with self.subTest(words=words):
                a, session, done = self.pending(Intent("approve", source="llm", ask=words))
                run(a.on_user_text(session, words))
                self.assertEqual(done, [])
                self.assertEqual(session.reports, [self.QUESTION])
                self.assertIn("order", session.context["offers"])

    def test_a_complaint_about_repeated_questions_is_answered_not_offered_as_an_order(self):
        words = "왜 계속 똑같은 말을 묻는 거지"
        ask = "왜 계속 똑같은 말을 묻는지 알려줘."
        self.assertTrue(phrases.asks(words) and not phrases.requests(words))
        for kind in ("dev", "rex_command"):
            with self.subTest(kind=kind):
                session = FakeSession()
                session.held = True
                devloop = FakeDevLoop()
                devloop.start = mock.Mock(wraps=devloop.start)
                a = self.make(Intent(kind, ask=ask, source="llm"), devloop=devloop)
                run(a.on_user_text(session, words))
                self.assertEqual(session.reports, ["요약된 답이에요."])
                self.assertFalse(any("이렇게 하면 될까요?" in report for report in session.reports))
                self.assertNotIn("order", session.context.get("offers", {}))
                devloop.start.assert_not_called()
                self.assertEqual(devloop.task.request, "노래 카드 없애 줘")

    def test_a_rejection_pops_the_order_without_running_it(self):
        for source in ("rules", "llm"):
            with self.subTest(source=source):
                a, session, done = self.pending(Intent("reject", source=source, ask="아니"))
                run(a.on_user_text(session, "아니"))
                self.assertEqual(done, [])
                self.assertEqual(session.reports, ["알겠어요. 하지 않을게요."])
                self.assertNotIn("order", session.context["offers"])

    def test_no_acknowledgement_while_an_order_waits_for_an_answer(self):
        async def go(session):
            return None

        for kind in ("", "approve", "reject"):
            with self.subTest(kind=kind):
                session = FakeSession()
                session.held = True
                a = self.make()
                a.offer(session, "order", go=go, question=self.QUESTION)
                run(a.acknowledge(session, {"kind": kind}))
                self.assertEqual(session.acks, [])
        session = FakeSession()
        session.held = True
        a = self.make()
        a.offer(session, "order", go=go, question=self.QUESTION)
        session.context["offers"]["order"]["at"] = time.time() - actions.OFFER_TTL_S["order"] - 1
        run(a.acknowledge(session, {"kind": ""}))
        self.assertIn(session.acks[0], actions.ACKS[""])


if __name__ == "__main__":
    unittest.main()
