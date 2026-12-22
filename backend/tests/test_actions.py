import asyncio
import json
import sys
import tempfile
import time
import unittest
from unittest import mock
from dataclasses import dataclass
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import actions
import weather as weather_mod
from actions import Actions


@dataclass
class Intent:
    kind: str
    query: str = ""
    args: dict = None
    confidence: float = 1.0
    source: str = "rules"


class FakeSession:
    def __init__(self, location=None):
        self.id = "s1"
        self.location = location
        self.transcript = []
        self.context = {}
        self.busy_actions = 0
        self.sent = []
        self.reports = []
        self.acks = []
        self.held = 0
        self.released = 0
        self.early_held = False
        self.mode = "continuous"
        self.music_playing = False
        self.called = False

    async def hold_haru(self):
        self.held += 1

    async def ack(self, text):
        self.acks.append(text)

    async def release_haru(self):
        self.released += 1

    async def music_requested(self):
        self.sent.append({"type": "music_requested"})
        self.music_playing = True

    def addressed(self):
        return self.mode == "tap" or self.called

    async def send_json(self, payload):
        self.sent.append(json.loads(payload))

    async def report(self, text):
        self.reports.append(text)

    def of(self, kind):
        return [m for m in self.sent if m["type"] == kind]


class FakeRouter:
    def __init__(self, intent):
        self.intent = intent

    def classify(self, text, ctx=None):
        return self.intent


class FakeRoles:
    def __init__(self, songs=None):
        self.songs = songs
        self.json_text = None
        self.prompts = []

    def call_role(self, role, messages, max_tokens=600, json_mode=False):
        self.prompts.append(messages[-1]["content"])
        if json_mode and self.json_text is not None:
            return SimpleNamespace(text=self.json_text)
        if json_mode and self.songs is not None:
            return SimpleNamespace(text=json.dumps({"songs": self.songs}, ensure_ascii=False))
        return SimpleNamespace(text="요약된 답이에요.")


class FakeWeather:
    delay = 0.0
    day_offsets = staticmethod(weather_mod.day_offsets)

    def current(self, lat, lon):
        time.sleep(self.delay)
        return weather_mod.Weather(temp_c=-0.5, feels_c=-4.2, humidity=60, precip_mm=0, wind_ms=3, code=61,
                                   condition="rain", is_day=True,
                                   hourly=[weather_mod.HourPoint("09시", 0.0, 70.0)], label_ko="비")

    def place_name(self, lat, lon):
        return "대전광역시 유성구"

    def weather_card(self, w, place):
        return weather_mod.weather_card(w, place)


class FakeScenes:
    def scene_for(self, ctx, history=(), rng=None, creative=None):
        return {"id": f"s{len(history)}", "theme": "rain", "palette": {"bg": ["#000000", "#111111"], "orb": ["#ffffff"]},
                "particles": {"kind": "rain", "density": 0.5, "speed": 0.5, "wind": 0}}


class FakeMusic:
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
        return ("기타", "깃허브") if "아니라" in text else None

    def learn_correction(self, wrong, right):
        self.learned.append((wrong, right))

    def record(self, *a, **k):
        self.recorded.append((a, k))

    def agent_context(self, n):
        return ""


class FakeDevLoop:
    def __init__(self):
        self.decisions = []
        self.task = SimpleNamespace(id="t1", stage="awaiting_approval", issue_number=40, pr_number=41, version="")

    def active(self):
        return [self.task]

    def approve(self, task):
        self.decisions.append(("approve", task.id))
        return task

    def reject(self, task, reason):
        self.decisions.append(("reject", task.id))
        return task

    def card(self, task):
        return {"id": f"dev-{task.id}", "kind": "briefing", "title": "PR", "blocks": []}

    def speech(self, task):
        return "PR 상태예요."


def run(coro):
    return asyncio.run(coro)


class SpeechTextTest(unittest.TestCase):
    def test_particles_follow_final_sound(self):
        cases = [("대전광역시 동구", "은", "는", "대전광역시 동구는"), ("서울특별시 중구", "은", "는", "서울특별시 중구는"),
                 ("맑음", "이고", "고", "맑음이고"), ("GitHub", "으로", "로", "GitHub로"), ("Rex 세션", "을", "를", "Rex 세션을"), ("서울", "으로", "로", "서울로"),
                 ("좋은 날", "이에요", "예요", "좋은 날이에요"), ("나비야", "이에요", "예요", "나비야예요"),
                 ("Snow", "이에요", "예요", "Snow예요"), ("버전 3", "은", "는", "버전 3은")]
        for word, a, b, expected in cases:
            self.assertEqual(actions.josa(word, a, b), expected)

    def test_temperatures_are_spoken_in_korean(self):
        self.assertEqual(actions.temp_ko(-2.4), "영하 2도")
        self.assertEqual(actions.temp_ko(-0.4), "0도")
        self.assertEqual(actions.temp_ko(12.6), "13도")


class ActionsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        actions.STATE_FILE = Path(self.tmp.name) / "state.json"

    def tearDown(self):
        self.tmp.cleanup()

    def make(self, intent, **kw):
        deps = SimpleNamespace(memory=kw.pop("memory", None))
        return Actions(deps, router=FakeRouter(intent), roles=FakeRoles(), weather=FakeWeather(),
                       scenes=FakeScenes(), music=kw.pop("music", FakeMusic()), observer=kw.pop("observer", None),
                       devloop=kw.pop("devloop", None), agent=kw.pop("agent", None))

    def test_weather_sends_card_scene_and_exact_report(self):
        session = FakeSession({"lat": 36.3, "lon": 127.4})

        async def flow():
            await self.make(Intent("weather")).on_user_text(session, "오늘 날씨 어때?")
            self.assertEqual(session.of("scene"), [], "speech must not wait for the scene")
            await asyncio.sleep(0.05)

        run(flow())
        self.assertEqual(session.of("card")[0]["card"]["kind"], "weather")
        self.assertEqual(session.of("scene")[0]["scene"]["particles"]["kind"], "rain")
        self.assertEqual(session.reports[0],
                         "대전광역시 유성구는 비고, 0도예요. 체감은 영하 4도고요. 오늘 강수 확률은 최대 70퍼센트예요.")

    def test_checked_requests_stop_the_conversation_and_are_answered_by_spoken_clips(self):
        FakeWeather.delay = 0.0
        session = FakeSession({"lat": 36.3, "lon": 127.4})
        run(self.make(Intent("weather")).on_user_text(session, "오늘 날씨 어때?"))
        self.assertEqual((session.held, session.released), (1, 1))
        self.assertEqual(session.acks, [], "a fast answer needs no acknowledgement")

        FakeWeather.delay = 0.15
        actions.ACK_DELAY_S = 0.05
        session = FakeSession({"lat": 36.3, "lon": 127.4})
        run(self.make(Intent("weather")).on_user_text(session, "오늘 날씨 어때?"))
        self.assertEqual(session.acks, ["네, 확인해 볼게요."])
        self.assertEqual(session.reports[0].startswith("대전광역시 유성구는"), True)

        FakeWeather.delay = 0.0
        session = FakeSession({"lat": 36.3, "lon": 127.4})
        run(self.make(Intent("chat")).on_user_text(session, "좋은 아침이야"))
        self.assertEqual((session.held, session.released), (0, 0), "small talk stays with the conversation")
        self.assertEqual(session.reports, [])

    def test_a_question_is_answered_by_a_clip_from_the_conversation_record(self):
        session = FakeSession()
        session.transcript = [("user", "작업 현황 보고해 줘"), ("assistant", "두 탭이 작업 중이에요.")]
        a = self.make(Intent("chat"))
        run(a.on_user_text(session, "그럼 이제 뭐 하면 돼?"))
        self.assertEqual((session.held, session.released), (1, 1), "the conversation cannot guess the answer")
        self.assertEqual(session.reports, ["요약된 답이에요."])

    def test_an_early_stop_is_kept_for_checked_requests_and_lifted_for_small_talk(self):
        session = FakeSession()
        session.early_held = True
        run(self.make(Intent("weather")).on_user_text(session, "오늘 날씨 어때?"))
        self.assertEqual((session.early_held, session.held), (False, 1))

        session = FakeSession()
        session.early_held = True
        run(self.make(Intent("chat")).on_user_text(session, "날씨 얘기는 됐고, 오늘 기분 좋다"))
        self.assertEqual((session.early_held, session.held, session.released), (False, 0, 1))

    def test_recall_is_answered_from_what_was_actually_said(self):
        roles = FakeRoles()
        roles.json_text = json.dumps({"found": True, "answer": "체감 온도는 영하 7도라고 했어요."}, ensure_ascii=False)
        session = FakeSession()
        session.transcript = [("user", "오늘 날씨 어때?"), ("assistant", "대전광역시 동구는 맑음이고, 영하 3도예요. 체감은 영하 7도고요.")]
        a = self.make(Intent("recall"))
        a.roles = roles
        run(a.on_user_text(session, "체감 온도는 몇 도라고 했지?"))
        self.assertIn("벨로디: 대전광역시 동구는 맑음이고, 영하 3도예요. 체감은 영하 7도고요.", roles.prompts[0])
        self.assertIn("보스의 후속 질문: 체감 온도는 몇 도라고 했지?", roles.prompts[0])
        self.assertEqual(session.reports, ["체감 온도는 영하 7도라고 했어요."])
        self.assertEqual((session.held, session.released), (1, 1))

        roles.json_text = json.dumps({"found": False, "answer": ""})
        session = FakeSession()
        run(a.on_user_text(session, "내일 날씨는 뭐라고 했지?"))
        self.assertEqual(session.reports, ["그건 제가 방금 말하지 않았어요. 새로 확인해 볼까요?"])

    def test_time_is_answered_with_the_real_clock(self):
        from datetime import datetime

        cases = [
            (datetime(2026, 12, 22, 15, 7), "지금은 오후 3시 7분이에요."),
            (datetime(2026, 12, 22, 9, 0), "지금은 오전 9시예요."),
            (datetime(2026, 12, 22, 0, 5), "지금은 오전 12시 5분이에요."),
            (datetime(2026, 12, 22, 12, 0), "지금은 오후 12시예요."),
        ]
        for now, expected in cases:
            with self.subTest(now=now):
                session = FakeSession()
                with mock.patch.object(actions, "datetime") as dt:
                    dt.now.return_value = now
                    run(self.make(Intent("time")).on_user_text(session, "지금 몇 시야?"))
                self.assertEqual(session.reports, [expected])
                self.assertEqual((session.held, session.released), (1, 1))

    def test_time_rule_does_not_steal_weather_or_questions_about_elapsed_time(self):
        import router as real_router

        for text, kind in (("오늘 날씨 어때?", "weather"), ("그 영화 몇 시간 걸려?", None)):
            with self.subTest(text=text):
                intent = real_router._match_rules(text, False, frozenset())
                self.assertEqual(intent.kind if intent else None, kind)

    def test_weather_without_location_asks_instead_of_guessing(self):
        session = FakeSession(None)
        run(self.make(Intent("weather")).on_user_text(session, "날씨"))
        self.assertEqual(session.of("card"), [])
        self.assertIn("위치", session.reports[0])

    def test_tomorrow_is_answered_with_tomorrows_forecast_not_todays_weather(self):
        class ForecastWeather(FakeWeather):
            def forecast(self, lat, lon, day, fetch=None, today=None, label=None):
                return weather_mod.DayForecast(
                    label=label or {1: "내일", 2: "모레"}[day], date="2026-12-23", temp_max=5.4, temp_min=-2.2, precip_max=70.0,
                    peak_hour="14시", code=61, condition="rain", is_snow=False, label_ko="비",
                    hourly=[weather_mod.HourPoint("14시", 4.0, 70.0)],
                )

            def day_offsets(self, when, today):
                return weather_mod.day_offsets(when, today)

            def day_card(self, f, place):
                return weather_mod.day_card(f, place)

        session = FakeSession({"lat": 36.3, "lon": 127.4})
        intent = Intent("weather", "내일 비 와?", {"when": "내일"})
        a = self.make(intent)
        a.weather = ForecastWeather()
        run(a.on_user_text(session, intent.query))
        card = session.of("card")[0]["card"]
        self.assertEqual(card["title"], "대전광역시 유성구 내일 날씨")
        self.assertEqual(session.reports[0], "대전광역시 유성구는 내일 비고, 최고 5도예요. 최저는 영하 2도고요. 14시쯤 비 올 확률이 70퍼센트예요.")
        self.assertNotIn("오늘 강수 확률", session.reports[0])

    def test_last_known_location_is_reused(self):
        a = self.make(Intent("weather"))
        run(a.on_user_text(FakeSession({"lat": 36.3, "lon": 127.4}), "날씨"))
        later = FakeSession(None)
        run(self.make(Intent("weather")).on_user_text(later, "날씨"))
        self.assertEqual(later.of("card")[0]["card"]["kind"], "weather")

    def test_music_offer_then_approval_plays_prepared_track_and_queues_rest(self):
        music = FakeMusic()
        session = FakeSession()
        a = self.make(Intent("music", query="겨울", args={"action": "play", "query": "겨울", "mood": "신나는"}), music=music)

        async def flow():
            await a.on_user_text(session, "신나는 겨울 노래 틀어줘")
            self.assertEqual((session.held, session.released), (1, 1))
            self.assertIn("music", session.context["offers"])
            self.assertEqual(session.of("music")[0]["action"], "offer")
            self.assertIn("틀어 드릴까요", session.reports[-1])
            import router as real_router

            a.router = real_router  # the real router must see the offer this lane keeps
            await a.on_user_text(session, "응 좋아, 틀어줘")
            self.assertEqual((session.held, session.released), (2, 2), "an approval is answered by the music, not by talk")
            await asyncio.sleep(0.1)

        run(flow())
        self.assertEqual(music.queries, ["신나는 겨울"])
        plays = [m for m in session.of("music") if m["action"] == "play"]
        self.assertEqual(len(plays), 1)
        self.assertTrue(plays[0]["track"]["url"].endswith("/media/vid0aaaa.m4a"))
        self.assertEqual(plays[0]["track"]["lyrics"], [{"t_ms": 0, "text": "라라"}])
        queued = [m["track"]["id"] for m in session.of("music") if m["action"] == "queue"]
        self.assertEqual(queued, ["vid1aaaa", "vid2aaaa"])
        self.assertTrue(session.of("scene"))
        order = [m["action"] if m["type"] == "music" else m["type"] for m in session.sent]
        self.assertLess(order.index("music_requested"), order.index("play"), "the conversation closes before the song is sent")

    def test_small_talk_during_music_is_answered_by_a_clip_only_when_meant_for_velody(self):
        a = self.make(Intent("chat"))
        session = FakeSession()
        run(a.on_user_text(session, "오늘 기분 좋다"))
        self.assertEqual(session.reports, [], "without music the conversation answers small talk itself")

        session = FakeSession()
        session.music_playing = True
        run(a.on_user_text(session, "하얀 눈이 내리네"))
        self.assertEqual(session.reports, [], "lyrics heard in continuous mode are not answered")
        self.assertEqual(a.roles.prompts, [])

        session.called = True
        session.transcript = [("user", "벨로디, 오늘 기분 어때?")]
        run(a.on_user_text(session, "벨로디, 오늘 기분 어때?"))
        self.assertEqual(session.reports, ["요약된 답이에요."])
        self.assertIn("보스가 방금 한 말: 벨로디, 오늘 기분 어때?", a.roles.prompts[0])

        session = FakeSession()
        session.music_playing = True
        session.mode = "tap"
        run(a.on_user_text(session, "이 노래 좋다"))
        self.assertEqual(session.reports, ["요약된 답이에요."], "pushing to talk is talking to Velody")

    def test_resuming_or_skipping_music_closes_the_conversation_before_the_command(self):
        for action in ("resume", "next"):
            session = FakeSession()
            run(self.make(Intent("music", args={"action": action})).on_user_text(session, "다시 틀어줘"))
            order = [m["action"] if m["type"] == "music" else m["type"] for m in session.sent]
            self.assertEqual(order, ["music_requested", action], action)

    def test_question_about_what_was_said_is_left_to_the_conversation(self):
        memory = FakeMemory()
        session = FakeSession()
        question = Intent("memory", "체감 온도는 몇 도라고 했지?", {"action": "remember", "fact": "체감 온도는 몇 도라고 했지?"}, 0.7, "llm")
        run(self.make(question, memory=memory).on_user_text(session, question.query))
        self.assertEqual(session.reports, [])
        self.assertEqual(memory.recorded, [])
        statement = Intent("memory", "내가 아침에 커피 마시는 거 좋아한다는 거 기억해", {"action": "remember"}, 0.8, "llm")
        run(self.make(statement, memory=memory).on_user_text(session, statement.query))
        self.assertEqual(session.reports, ["기억해 둘게요."])
        self.assertEqual(len(memory.recorded), 1)

    def test_curated_songs_keep_canonical_names_and_skip_unmatched_uploads(self):
        roles = FakeRoles(songs=[{"title": "Snowman", "artist": "Sia"}, {"title": "겨울잠", "artist": "아이유"},
                                 {"title": "없는노래", "artist": "Nobody"}])
        a = self.make(Intent("music", query="겨울", args={"action": "play", "query": "겨울", "mood": "신나는"}))
        a.roles = roles
        a.state["played"] = [{"id": "old", "title": "Last Christmas", "artist": "Wham!"}]
        session = FakeSession()
        run(a.on_user_text(session, "신나는 겨울 노래 틀어줘"))
        offer = session.of("music")[0]
        self.assertEqual([(t["id"], t["title"], t["artist"]) for t in offer["tracks"]],
                         [("snow1aaa", "Snowman", "Sia"), ("iu1aaaaa", "겨울잠", "아이유")])
        self.assertIn("Wham! - Last Christmas", roles.prompts[0])
        self.assertEqual(session.reports[-1], "2곡을 준비했어요. 첫 곡은 Sia의 Snowman이에요. 이대로 틀어 드릴까요?")

    def test_a_chart_not_yet_in_the_conversation_is_looked_up_before_songs_are_offered(self):
        class ChartRoles(FakeRoles):
            def call_role(self, role, messages, max_tokens=600, json_mode=False):
                self.prompts.append(messages[-1]["content"])
                if not json_mode:
                    return SimpleNamespace(text="")
                found = "10. 아이유 - 겨울잠" in self.prompts[-1]  # the last rank: only the full answer has it
                if not found:
                    return SimpleNamespace(text='{"need_list": true, "songs": []}')
                return SimpleNamespace(text=json.dumps({"count": 2, "songs": [
                    {"title": "Snowman", "artist": "Sia"}, {"title": "겨울잠", "artist": "아이유"}]}, ensure_ascii=False))

        asked = []

        def ask(prompt, timeout):
            asked.append(prompt)
            ranks = [f"{i}. 가수{i} - 노래 제목이 꽤 긴 곡 {i}" for i in range(1, 10)] + ["10. 아이유 - 겨울잠"]
            return {"ok": True, "answer": "멜론 톱100, 오전 9시 기준\n" + "\n".join(ranks)}

        a = self.make(Intent("music", query="차트", args={"action": "play", "query": "최신 차트"}),
                      agent=SimpleNamespace(ask=ask))
        a.roles = ChartRoles()
        session = FakeSession()
        run(a.on_user_text(session, "최신 차트 1위부터 틀어줘"))
        self.assertEqual(session.reports[0], "먼저 그 목록부터 확인해 볼게요.")
        self.assertEqual(len(asked), 1, "the chart is looked up once")
        self.assertEqual([(t["title"], t["artist"]) for t in session.of("music")[0]["tracks"]],
                         [("Snowman", "Sia"), ("겨울잠", "아이유")])

    def test_a_newer_music_request_replaces_one_still_being_prepared(self):
        class SlowFirst(FakeMusic):
            def playlist(self, query, count=6):
                if "느린" in query:
                    time.sleep(0.3)
                return [{"id": f"{query[:2]}{i}aaaaa", "title": f"{query} {i}", "artist": "가수", "duration_ms": 200000}
                        for i in range(3)]

        session = FakeSession()
        slow = self.make(Intent("music", args={"action": "play", "query": "느린 노래"}), music=SlowFirst())
        fast = self.make(Intent("music", args={"action": "play", "query": "빠른 노래"}), music=SlowFirst())
        fast._ready, fast.state = slow._ready, slow.state

        async def both():
            first = asyncio.create_task(slow.on_user_text(session, "느린 노래 틀어줘"))
            await asyncio.sleep(0.05)
            await fast.on_user_text(session, "아니 빠른 노래 틀어줘")
            await first

        run(both())
        offers = [m for m in session.of("music") if m["action"] == "offer"]
        self.assertEqual(len(offers), 1, "only the newest request is offered")
        self.assertEqual(offers[0]["tracks"][0]["title"], "빠른 노래 0")
        self.assertEqual(len([r for r in session.reports if "준비했어요" in r]), 1)

    def test_offer_is_shown_once_and_cleared_when_declined(self):
        session = FakeSession()
        a = self.make(Intent("music", query="겨울", args={"action": "play", "query": "겨울"}))
        run(a.on_user_text(session, "겨울 노래 틀어줘"))
        self.assertEqual([c["card"]["id"] for c in session.of("card")], [], "the phone draws the offer itself")
        a.router = FakeRouter(Intent("reject"))
        run(a.on_user_text(session, "다른 거"))
        self.assertEqual(session.of("music")[-1], {"type": "music", "action": "offer", "track": None, "tracks": []})

    def test_a_reject_that_says_how_to_pick_picks_again_with_the_correction(self):
        session = FakeSession()
        a = self.make(Intent("music", query="최신 차트", args={"action": "play", "query": "최신 차트"}))
        run(a.on_user_text(session, "최신 차트 틀어줘"))
        a.roles = FakeRoles(songs=[{"title": "Snowman", "artist": "Sia"}, {"title": "겨울잠", "artist": "아이유"}])
        a.router = FakeRouter(Intent("reject", source="llm"))
        run(a.on_user_text(session, "여섯 곡을 고르면 안 돼"))
        self.assertIn("여섯 곡을 고르면 안 돼 (앞서 요청: 최신 차트)", a.roles.prompts[0])
        self.assertEqual(len(session.of("music")[-1]["tracks"]), 2, "a new list is offered, not just cleared")
        self.assertNotIn("어떤 느낌으로 다시 찾아볼까요?", session.reports)

    def test_release_offer_installs_on_the_phone_by_voice_or_button(self):
        for answer in ("voice", "button"):
            session = FakeSession()
            a = self.make(Intent("approve"))
            session.context["offers"] = {"update": {"version": "1.0.1", "at": time.time()}}
            if answer == "voice":
                run(a.on_user_text(session, "응 업데이트해"))
            else:
                run(a.on_control(session, {"type": "card_action", "card_id": "dev-abc", "action": "install_update"}))
            self.assertEqual(session.of("app_update"), [{"type": "app_update", "version": "1.0.1"}], answer)
            self.assertIn("업데이트", session.reports[-1])

    def pr_pending(self, devloop, extra=None):
        import router as real_router

        session = FakeSession()
        session.context["offers"] = {"dev": {"task_id": "t1", "at": time.time()}, **(extra or {})}
        a = self.make(Intent("chat"), devloop=devloop)
        a.router = real_router
        return a, session

    def test_a_decision_names_the_pull_request_that_was_pending_when_the_boss_started_speaking(self):
        devloop = FakeDevLoop()
        a, session = self.pr_pending(devloop)
        # The boss said "승인해" while PR t1 was pending; before the words were classified, PR t2 took the slot.
        a.router = SimpleNamespace(classify=lambda text, ctx=None: Intent(
            "approve", args={"target": "dev", "task_id": "t1"}, confidence=0.96, source="rules"))
        session.context["offers"]["dev"] = {"task_id": "t2", "at": time.time()}
        run(a.on_user_text(session, "승인해"))
        self.assertEqual(devloop.decisions, [], "the approval must not land on a different PR")
        self.assertIn("바뀌었어요", session.reports[-1])
        self.assertIn("dev", session.context["offers"])
        import router as real_router

        a.router = real_router
        devloop.task.id = "t2"
        run(a.on_user_text(session, "승인해"))  # said again: now it is about the PR on screen
        self.assertEqual(devloop.decisions, [("approve", "t2")])

    def test_casual_yes_never_merges_a_pull_request(self):
        for utterance in ("네", "응", "좋아", "좋아 틀어줘", "그래 해줘", "아니", "다른 거"):
            devloop = FakeDevLoop()
            a, session = self.pr_pending(devloop)
            run(a.on_user_text(session, utterance))
            self.assertEqual(devloop.decisions, [], utterance)
            self.assertIn("dev", session.context["offers"], utterance)

    def test_explicit_phrase_or_card_tap_decides_the_pull_request(self):
        for utterance, decision in (("승인해", "approve"), ("PR 머지해 줘", "approve"), ("병합하고 릴리즈해", "approve"),
                                    ("반려해", "reject")):
            devloop = FakeDevLoop()
            a, session = self.pr_pending(devloop)
            run(a.on_user_text(session, utterance))
            self.assertEqual(devloop.decisions, [(decision, "t1")], utterance)
        devloop = FakeDevLoop()
        a, session = self.pr_pending(devloop)
        run(a.on_control(session, {"type": "card_action", "card_id": "dev-t1", "action": "approve"}))
        self.assertEqual(devloop.decisions, [("approve", "t1")])

    def test_approval_announces_ci_wait_before_waiting(self):
        devloop = FakeDevLoop()
        a, session = self.pr_pending(devloop)
        run(a.on_user_text(session, "승인해"))
        self.assertEqual(devloop.decisions, [("approve", "t1")])
        self.assertEqual(session.reports[0], "CI 통과를 기다리고 있어요.")
        self.assertEqual(session.reports[-1], "PR 상태예요.")

    def test_music_yes_goes_to_the_music_offer_even_with_a_pull_request_waiting(self):
        devloop = FakeDevLoop()
        tracks = [{"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}]
        a, session = self.pr_pending(devloop, {"music": {"tracks": tracks, "query": "겨울", "at": time.time()}})

        async def flow():
            await a.on_user_text(session, "응 틀어줘")
            await asyncio.sleep(0.05)

        run(flow())
        self.assertEqual(devloop.decisions, [])
        self.assertEqual([m["action"] for m in session.of("music")][:1], ["play"])
        self.assertIn("dev", session.context["offers"])

    def test_stale_offers_expire(self):
        session = FakeSession()
        session.context["offers"] = {"music": {"tracks": [{"id": "x", "title": "t"}], "query": "q",
                                               "at": time.time() - 3600}}
        run(self.make(Intent("approve")).on_user_text(session, "응"))
        self.assertEqual(session.of("music"), [])
        self.assertIn("없어요", session.reports[0])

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
        tracks = [{"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}]
        session.context["offers"] = {"music": {"tracks": tracks, "query": "겨울", "at": time.time()}}
        run(a.on_user_text(session, "틀어줘"))
        self.assertIn("문제가 생겼어요", session.reports[-1])
        self.assertIn("music", session.context["offers"], "the offer survives a failed preparation")
        run(a.on_user_text(session, "틀어줘"))
        self.assertEqual([m["action"] for m in session.of("music")], ["play"])
        self.assertNotIn("music", session.context["offers"])

    def test_tracks_evicted_from_the_cache_are_downloaded_again(self):
        music = FakeMusic()
        session = FakeSession()
        a = self.make(Intent("approve"), music=music)
        track = {"id": "vid0aaaa", "title": "곡0", "artist": "가수0", "duration_ms": 200000}

        async def twice():
            first = await a.ready(track)
            first["url"] = first["url"].replace("/media/", "/missing/")
            second = await a.ready(track)

        run(twice())
        self.assertEqual(music.prepared, ["vid0aaaa", "vid0aaaa"], "a prepared track whose file is gone is fetched again")
        self.assertIn("/media/", track["url"])

    def test_prefetch_of_a_replaced_playlist_does_not_leak_into_the_new_one(self):
        class SlowMusic(FakeMusic):
            def prepare(self, track_id):
                if track_id == "old1aaaa":
                    time.sleep(0.2)
                return super().prepare(track_id)

        session = FakeSession()
        a = self.make(Intent("approve"), music=SlowMusic())
        old = [{"id": "old0aaaa", "title": "옛곡", "artist": "가수", "duration_ms": 200000},
               {"id": "old1aaaa", "title": "옛곡2", "artist": "가수", "duration_ms": 200000}]
        new = [{"id": "new0aaaa", "title": "새곡", "artist": "가수", "duration_ms": 200000},
               {"id": "new1aaaa", "title": "새곡2", "artist": "가수", "duration_ms": 200000}]

        async def flow():
            a.offer(session, "music", tracks=old, query="옛날")
            await a.on_user_text(session, "틀어줘")  # the old playlist's second song starts downloading slowly
            a.offer(session, "music", tracks=new, query="새것")
            await a.on_user_text(session, "틀어줘")  # a new playlist replaces it right away
            await asyncio.sleep(0.4)

        run(flow())
        queued = [m["track"]["id"] for m in session.of("music") if m["action"] == "queue"]
        self.assertEqual(queued, ["new1aaaa"])

    def test_reject_without_offer_says_nothing_pending(self):
        session = FakeSession()
        run(self.make(Intent("reject")).on_user_text(session, "아니"))
        self.assertIn("없어요", session.reports[0])

    def test_spoken_correction_is_learned(self):
        memory = FakeMemory()
        session = FakeSession()
        run(self.make(Intent("memory"), memory=memory).on_user_text(session, "기타가 아니라 깃허브야"))
        self.assertEqual(memory.learned, [("기타", "깃허브")])
        self.assertEqual(session.reports[0], "알겠어요. 앞으로 기타는 깃허브로 알아들을게요.")

    def test_rex_status_uses_observer_and_reports_summary(self):
        observer = SimpleNamespace(tab_brief=lambda n: ["- velo / 빌드 (working) 지금 테스트 중"],
                                   waiting_decisions=lambda: [{"tab": "velo"}])
        session = FakeSession()
        run(self.make(Intent("rex_status"), observer=observer).on_user_text(session, "세션 상황 알려줘"))
        card = session.of("card")[0]["card"]
        self.assertEqual(card["blocks"][0]["value"], "1")
        self.assertEqual(session.reports, ["요약된 답이에요."])

    def test_agent_answer_patches_progress_card(self):
        agent = SimpleNamespace(ask=lambda prompt, timeout: {"ok": True, "answer": "검색해 보니 내일은 맑아요."})
        session = FakeSession()
        run(self.make(Intent("research"), agent=agent).on_user_text(session, "내일 부산 날씨 찾아봐"))
        self.assertEqual(session.of("card")[0]["card"]["blocks"][0]["type"], "progress")
        patch = session.of("card_patch")[0]
        self.assertEqual(patch["ops"][1]["block"]["text"], "검색해 보니 내일은 맑아요.")
        self.assertEqual(session.reports, ["검색해 보니 내일은 맑아요."])

    def test_failure_is_spoken_not_swallowed(self):
        def boom(prompt, timeout):
            raise RuntimeError("agent down")

        session = FakeSession()
        run(self.make(Intent("research"), agent=SimpleNamespace(ask=boom)).on_user_text(session, "조사해줘"))
        self.assertIn("문제가 생겼어요", session.reports[-1])
        self.assertEqual(session.busy_actions, 0)


if __name__ == "__main__":
    unittest.main()
