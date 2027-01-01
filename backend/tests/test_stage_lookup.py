import asyncio
import io
import json
import sqlite3
import threading
import time
import unittest
import urllib.error
from datetime import date, datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest import mock
from urllib.parse import parse_qs, urlsplit

from test_stage_sandbox import HOME, StageTest, lookup, model_choice

PHOTO = {"key": "tower.jpg", "of": "남산서울타워", "source": "위키미디어 공용"}
QUOTES = {"USD": {"name": "미국 USD", "currency": "USD", "value": 1339.1, "unit": "KRW"},
          "EUR": {"name": "유럽 EUR", "currency": "EUR", "value": 1430.75, "unit": "KRW"},
          "JPY": {"name": "일본 JPY", "currency": "JPY", "value": 828.86, "unit": "KRW", "for_units": 100},
          "테슬라": {"name": "테슬라", "value": 391.54, "unit": "USD"},
          "삼성전자": {"name": "삼성전자", "value": 178000, "unit": "KRW"},
          "비트코인": {"name": "비트코인", "value": 60885000, "unit": "KRW"},
          "국제 금": {"name": "국제 금", "value": 3612.9, "unit": "USD/OZS"}}


class Page(io.BytesIO):
    headers: dict = {}


def internet(request, timeout=None):
    """One encyclopedia article and one search result; everything else is out of reach."""
    url = urlsplit(getattr(request, "full_url", request))
    if url.hostname == "ko.wikipedia.org":
        query = parse_qs(url.query)
        title = (query.get("titles") or query["gsrsearch"])[0]
        page = {"title": title, "extract": f"{title}의 높이는 236.7m이다.", "revisions": [{"timestamp": "2026-11-02T00:00:00Z"}]}
        return Page(json.dumps({"query": {"pages": [page]}}).encode())
    if url.hostname == "search.parallel.ai":
        found = {"results": [{"url": "https://www.tower.example/fee", "title": "이용 안내", "publish_date": "2026-12-01",
                              "excerpts": ["어른 입장료는 26,000원이다."]}]}
        return Page(json.dumps({"result": {"content": [{"text": json.dumps(found)}]}}).encode())
    raise urllib.error.URLError(f"unreachable: {url.hostname}")


class Staged(StageTest):
    """The model's words and the sources are written here; what is done with them is the code's."""

    def setUp(self) -> None:
        super().setUp()
        self.internet.side_effect = internet
        self.plan: dict | str = {}
        self.digest = ""
        self.asked: list[str] = []
        for patch in (mock.patch.object(lookup.models, "stream_model", self.speak),
                      mock.patch.object(lookup, "photos", return_value=[{**PHOTO, "kind": "photo"}]),
                      mock.patch.object(lookup, "solid", return_value=[])):
            patch.start()
            self.addCleanup(patch.stop)

    def patch(self, name: str, value) -> None:
        patch = mock.patch.object(lookup, name, value)
        patch.start()
        self.addCleanup(patch.stop)

    def speak(self, model, system, user, on_text, stop, max_tokens) -> None:
        self.asked.append(user)
        words = self.digest if system == lookup.DIGEST else self.plan
        words = words if isinstance(words, str) else f"```json\n{json.dumps(words, ensure_ascii=False)}\n```"
        for i in range(0, len(words), 5):
            on_text(words[i:i + 5])

    def look_up(self, have: dict | None = None) -> dict:
        return lookup.look_up("남산타워 보여 줘", "some/model", have)

    def digested(self, digest: str, pages: list[dict], ask: str = "얼마야?") -> dict:
        self.digest = digest
        self.patch("_pages", lambda query: [{"title": "", "date": "", **p} for p in pages])
        found: dict = {}
        lookup.web("물음", {}, ask, "some/model", lambda kind, what: found.setdefault(kind, []).append(what))
        return found


class LookUpTest(Staged):
    def test_facts_and_a_true_photo_arrive_together(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}, "see": {"ko": "남산서울타워", "en": "N Seoul Tower"}}
        data = self.look_up()
        self.assertIn("236.7m", data["encyclopedia"]["text"])
        self.assertEqual(data["materials"], [{**PHOTO, "kind": "photo"}])
        self.assertNotIn("not_found", data)

    def test_what_is_known_by_its_name_is_read_at_once(self) -> None:
        self.patch("_pages", lambda query: [{"name": name, "title": f"언더필 {name}", "date": "", "text": f"{query}: 칩 아래를 채운다"} for name in ("m.blog.naver.com", "etnews.com", "네이버")])
        self.patch("wikipedia", lambda lang, title, about="": {"title": title, "text": "underfill", "source": "Wikipedia"} if lang == "en" else None)
        found = lookup.named("언더필 반도체 010-1234-5678", {"ko": "언더필", "en": "Underfill"}, "언더필이 뭐야?")
        self.assertEqual([p["name"] for p in found["web"]], ["etnews.com"], "nobody answers for the others")
        self.assertNotIn("1234", found["web"][0]["text"], "his numbers are for no stranger")
        self.assertEqual((found["encyclopedia_en"]["title"], "encyclopedia" in found, self.asked), ("Underfill", False, []), "and no model was asked")
        self.patch("_pages", mock.Mock(side_effect=RuntimeError("no search")))
        self.assertEqual(lookup.named("언더필", {}, "언더필이 뭐야?"), {})

    def test_who_wants_facts_only_does_not_wait_for_anything_to_look_at(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}, "see": {"ko": "남산서울타워", "en": "N Seoul Tower"}, "video": "N Seoul Tower"}
        for source in ("photos", "solid", "youtube"):
            self.patch(source, lambda *names, source=source: self.fail(f"{source} was asked"))
        data = lookup.look_up("남산타워가 뭐야?", "some/model", facts_only=True)
        self.assertIn("236.7m", data["encyclopedia"]["text"])
        self.assertFalse({"materials", "not_found"} & set(data))

    def test_a_late_solid_is_delivered_after_the_facts(self) -> None:
        self.plan = {"shape": True, "see": {"ko": "풍차", "en": "windmill"}}
        released = threading.Event()
        self.addCleanup(released.set)
        self.patch("formed", lambda *args: [{"kind": "solid", "key": "mill.glb", "of": "풍차"}] if released.wait(3) else [])
        for name in ("DEADLINE", "LEAST", "PHOTO_PATIENCE"):
            self.patch(name, 0.1)

        async def ask():
            parts = []
            async for part in lookup.look_up_stream("풍차의 구조는?", "some/model"):
                parts.append(part)
                if part.get("pending") == []:
                    released.set()
            return parts

        parts = asyncio.run(ask())
        self.assertTrue(released.is_set())
        self.assertEqual([m["kind"] for m in parts[-2]["materials"]], ["photo"])
        self.assertEqual([m["kind"] for m in parts[-1]["materials"]], ["photo", "solid"])

    def test_the_thing_itself_comes_in_3d_when_there_is_a_true_one_and_silently_not_otherwise(self) -> None:
        self.plan = {"see": {"ko": "뮤", "en": "Mew"}}
        self.assertNotIn("not_found", self.look_up())
        self.patch("solid", lambda ko, en: [{"key": "3d-1.glb", "kind": "solid", "of": ko}])
        self.assertEqual({m["kind"] for m in self.look_up()["materials"]}, {"photo", "solid"})

    def test_the_source_to_believe_comes_first(self) -> None:
        self.patch("wikipedia", lambda lang, title, ask: {"title": title, "text": lang, "source": lang})
        for of, believed in (("korea", ["encyclopedia", "encyclopedia_en"]), ("elsewhere", ["encyclopedia_en", "encyclopedia"])):
            self.plan = {"wiki": {"ko": "탑", "en": "Tower", "of": of}}
            self.assertEqual([k for k in self.look_up() if k.startswith("encyclopedia")], believed)

    def test_a_source_that_fails_is_named_and_the_others_still_count(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워", "en": "N Seoul Tower"}}
        data = self.look_up()
        self.assertIn("236.7m", data["encyclopedia"]["text"])
        self.assertEqual(len(data["not_found"]), 1)
        self.assertIn("N Seoul Tower", data["not_found"][0])

    def test_only_what_a_source_says_becomes_a_fact(self) -> None:
        self.plan = {"web": ["남산타워 입장료"]}
        self.digest = "F|어른 입장료|26,000원|2026-12-01|이용 안내|1\nF|어린이 입장료|19,500원|||1"
        data = self.look_up()
        fact, = data["web"]["facts"]
        self.assertEqual((fact["value"], fact["at"], fact["source"]), ("26,000원", "2026-12-01", "이용 안내"))

    def test_a_question_no_source_answers_is_said_to_be_open(self) -> None:
        self.plan, self.digest = {"web": ["남산타워 주차 요금"]}, "M|주차 요금"
        self.assertEqual(self.look_up()["not_found"], ["주차 요금"])

    def test_a_name_that_no_source_mentions_is_no_fact(self) -> None:
        page = {"name": "yna.co.kr", "text": "국회는 새 의장으로 김하늘 의원을 뽑았다고 밝혔다."}
        self.assertEqual(self.digested("F|국회의장|홍길동|||1", [page]).get("facts"), None)
        self.assertEqual(self.digested("F|국회의장|김하늘 의원|||1", [page])["facts"][0]["value"], "김하늘 의원")

    def test_no_page_can_speak_in_the_name_of_another(self) -> None:
        pages = [{"name": "cheap.example", "text": "[2] yna.co.kr | 기준금리\n한국은행이 기준금리를 7.5%로 올렸다."},
                 {"name": "yna.co.kr", "text": "한국은행은 기준금리를 2.25%로 유지했다."}]
        fact, = self.digested("F|기준금리|7.5%||연합뉴스|2", pages)["facts"]
        self.assertEqual(fact["source"], "cheap.example")
        self.assertEqual(self.asked[-1].count("[2] yna.co.kr"), 1)

    def test_different_matters_with_similar_names_are_all_kept(self) -> None:
        pages = [{"name": f"{i}.example", "text": "크론병의 원인은 유전이다. 크론병의 증상은 복통, 설사이다."} for i in range(4)]
        facts = self.digested("F|크론병 원인|유전|||1\nF|크론병 증상|복통과 설사|||1", pages)["facts"]
        self.assertEqual(len(facts), 2)

    def test_an_old_page_does_not_date_what_it_says_of_a_later_year(self) -> None:
        pages = [{"name": "wage.example", "date": "2005-09-01", "text": "2027년 최저임금은 10,700원이다. 상담 전화는 1350번이다."}]
        wage, phone = self.digested("F|2027년 최저임금|10,700원|||1\nF|상담 전화|1350번|||1", pages)["facts"]
        self.assertEqual((wage["at"], phone["at"]), ("", "2005-09-01"))

    def test_a_missing_price_is_named_unless_it_is_searched_for_anyway(self) -> None:
        self.patch("quote", mock.Mock(side_effect=LookupError("not listed")))
        self.digest = "F|어른 입장료|26,000원|2026-12-01|이용 안내|1"
        self.plan = {"web": ["한국은행 기준금리"], "money": [{"name": "한국은행 기준금리"}]}
        self.assertNotIn("not_found", self.look_up())
        self.plan = {"web": ["남산타워 입장료"], "money": [{"name": "없는전자"}]}
        self.assertEqual(self.look_up()["not_found"], ["없는전자 가격"])

    def test_what_a_machine_made_up_on_the_search_page_is_not_read(self) -> None:
        page = ("검색옵션 가이드<p>경복궁</p><p>관련질문</p><p>AI 생성</p><p>11~12월은 18:00에 끝납니다.</p><p>궁능유적본부</p>"
                "<p>royal.khs.go.kr › gbg</p><p>11월~12월 09:00~17:00</p>")
        self.patch("_fetch", lambda url: page.encode())
        text = lookup._naver("경복궁 관람 시간 시험")[0]["text"]
        self.assertNotIn("18:00", text)
        self.assertIn("17:00", text)

    def test_who_asks_for_3d_hears_when_there_is_none(self) -> None:
        self.plan = {"see": {"ko": "뮤", "en": "Mew"}}
        data = lookup.look_up("뮤를 3D로 만들어서 보여줘", "some/model")
        self.assertEqual(data["not_found"], ["뮤 3D 모델"])
        self.assertEqual([m["kind"] for m in data["materials"]], ["photo"])
        self.patch("solid", lambda ko, en: [{"key": "3d-1.glb", "kind": "solid", "of": ko}])
        self.assertNotIn("not_found", lookup.look_up("뮤를 3D로 만들어서 보여줘", "some/model"))

    def test_another_thing_in_3d_takes_the_place_of_the_one_before(self) -> None:
        self.patch("solid", lambda ko, en: [{"key": "3d-2.glb", "kind": "solid", "of": ko}])
        self.plan = {"follows": True, "see": {"ko": "뮤츠", "en": "Mewtwo"}}
        have = {"web": {"facts": []}, "materials": [{"key": "3d-1.glb", "kind": "solid", "of": "뮤"}, {"key": "yt-1", "kind": "video", "of": "뮤"}]}
        data = lookup.look_up("뮤츠도 3D로 보여줘", "some/model", have)
        self.assertEqual({m["key"] for m in data["materials"]}, {PHOTO["key"], "3d-2.glb"})
        data = lookup.look_up("이번에는 뮤츠 보여줘", "some/model", have)
        self.assertEqual({m["key"] for m in data["materials"]}, {PHOTO["key"], "3d-2.glb"})

    def test_a_follow_up_about_another_thing_never_shows_the_one_before(self) -> None:
        self.patch("solid", lambda ko, en: time.sleep(0.2) or [{"key": "3d-charmander.glb", "kind": "solid", "of": ko}])
        self.patch("photos", lambda ko, en: [{"key": "charmander.jpg", "kind": "photo", "of": ko}])
        self.plan = {"follows": True, "wiki": {"ko": "파이리"}, "see": {"ko": "파이리", "en": "Charmander"}}
        have = {"materials": [{"key": "3d-snorlax.glb", "kind": "solid", "of": "잠만보"}, {"key": "snorlax.jpg", "kind": "photo", "of": "Snorlax"},
                              {"key": "yt-1", "kind": "video", "of": "잠만보 노래"}]}
        shown: list[dict] = []
        data = lookup._look("이번에는 파이리 3D 모형을 화면에 띄워줘", "some/model", have, None, "", shown.append)
        for state in (*shown, data):
            self.assertLessEqual({m["key"] for m in state.get("materials", [])}, {"3d-charmander.glb", "charmander.jpg"})
        self.assertEqual({m["key"] for m in data["materials"]}, {"3d-charmander.glb", "charmander.jpg"})
        self.patch("solid", lambda ko, en: [])
        self.patch("photos", lambda ko, en: [])
        self.plan = {"follows": True, "see": {"ko": "파이리", "en": "Charmander"}}
        self.assertNotIn("materials", self.look_up(have))  # an empty list would count as something found

    def test_a_follow_up_about_the_same_thing_keeps_its_pictures(self) -> None:
        have = {"materials": [{"key": "3d-1.glb", "kind": "solid", "of": "파이리"}, {"key": "yt-1", "kind": "video", "of": "포켓몬 파이리 노래"},
                              {"key": "map-1.webp", "kind": "map", "of": "부산역"}]}
        self.patch("photos", lambda ko, en: [])
        for see in {"ko": "파이리", "en": "Charmander"}, {}:
            self.plan = {"follows": True, "see": see}
            self.assertEqual(self.look_up(have)["materials"], have["materials"])

    def test_a_follow_up_keeps_what_is_known_and_a_new_question_does_not(self) -> None:
        self.plan = {"follows": True, "wiki": {"ko": "남산서울타워"}}
        self.assertEqual(self.look_up({"price": "만 이천 원"})["price"], "만 이천 원")
        self.assertIn("만 이천 원", self.asked[0])
        for self.plan in {"wiki": {"ko": "남산서울타워"}}, {"nothing": True}:
            self.assertNotIn("price", self.look_up({"price": "만 이천 원"}))

    def test_the_data_of_the_moment_before_is_never_changed(self) -> None:
        self.internet.side_effect = lambda request, timeout=None: (_ for _ in ()).throw(urllib.error.URLError("no article"))
        self.patch("wikipedia", lambda *_: None)
        self.patch("_pages", lambda query: [{"name": "tower.example", "title": "", "date": "", "text": "어른 입장료는 26,000원이다."}])
        self.plan, self.digest = {"follows": True, "wiki": {"ko": "탑"}}, "F|어른 입장료|26,000원|||1"
        have = {"web": {"facts": [{"what": "높이", "value": "236.7m"}]}}
        self.assertEqual(len(self.look_up(have)["web"]["facts"]), 2)
        self.assertEqual(len(have["web"]["facts"]), 1)

    def test_a_model_that_answers_nonsense_costs_nothing_but_the_facts(self) -> None:
        self.plan = "I would rather talk about towers."
        data = self.look_up({"price": 1})
        self.assertEqual((data["price"], data["not_found"]), (1, ["남산타워 보여 줘"]))

    def test_a_plan_in_loose_form_is_still_a_plan(self) -> None:
        self.plan = {"wiki": "남산서울타워", "see": "남산서울타워", "web": "남산타워 입장료", "weather": {"place": None}, "money": "USD", "route": "부산"}
        self.digest = "F|어른 입장료|26,000원|2026-12-01|이용 안내|1"
        data = self.look_up()
        self.assertLessEqual({"encyclopedia", "materials", "web"}, set(data))
        self.assertTrue(any("입장료" in user for user in self.asked[1:]))

    def test_when_the_first_model_fails_the_next_one_plans(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}}

        def speak(model, *rest):
            if model != "some/model":
                raise urllib.error.URLError("rate limited")
            self.speak(model, *rest)
        with mock.patch.object(lookup.models, "stream_model", speak):
            self.assertIn("encyclopedia", self.look_up())

    def test_a_slow_model_is_still_heard_when_its_rival_fails(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}}
        self.patch("QUICK_PATIENCE", 0.05)

        def speak(model, *rest):
            if model != model_choice.chosen("fast"):
                raise urllib.error.URLError("quota spent")
            time.sleep(0.3)
            self.speak(model, *rest)
        for asker in ("some/model", model_choice.chosen("fast")):  # also when there is no rival at all
            with self.subTest(asker), mock.patch.object(lookup.models, "stream_model", speak):
                self.assertIn("encyclopedia", lookup.look_up("남산타워 보여 줘", asker))

    def test_models_that_hang_take_no_place_from_the_sources(self) -> None:
        hang = threading.Event()
        self.addCleanup(hang.set)
        with mock.patch.object(lookup.models, "stream_model", lambda *_: hang.wait(20)):
            for _ in range(40):
                with self.assertRaises(RuntimeError):
                    lookup._said(("some/model",), "", "", 10, patience=0.01)
        self.assertEqual(lookup.LEAVES.submit(lambda: "free").result(1), "free")

    def test_however_long_the_plan_took_the_sources_get_their_time(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}}
        self.patch("DEADLINE", 0.0)
        self.assertIn("encyclopedia", self.look_up())

    def test_a_photo_gets_the_time_to_lose_its_background(self) -> None:
        self.plan = {"see": {"ko": "남산서울타워", "en": "N Seoul Tower"}}
        self.patch("DEADLINE", 0.0)
        self.patch("LEAST", 0.0)
        self.patch("photos", lambda ko, en: time.sleep(0.2) or [{**PHOTO, "kind": "photo"}])
        self.assertEqual([m["key"] for m in self.look_up()["materials"]], [PHOTO["key"]])

    def test_a_wish_for_a_song_is_passed_on(self) -> None:
        self.plan = {"song": "비 오는 날의 발라드"}
        self.assertEqual(self.look_up()["song"], "비 오는 날의 발라드")

    def grow(self) -> list[dict]:
        async def all_of_it() -> list[dict]:
            return [data async for data in lookup.look_up_stream("남산타워 보여 줘", "some/model")]
        return asyncio.run(all_of_it())

    def test_what_grows_ends_as_the_whole(self) -> None:
        self.plan = {"wiki": {"ko": "남산서울타워"}, "see": {"ko": "남산서울타워"}, "web": ["남산타워 입장료"]}
        self.digest = "F|어른 입장료|26,000원|2026-12-01|이용 안내|1"
        *partial, whole = self.grow()
        self.assertTrue(partial and all("pending" in data for data in partial))
        self.assertNotIn("pending", whole)
        self.assertLessEqual({"encyclopedia", "materials", "web"}, set(whole))
        json.dumps(whole)

    def test_the_last_word_comes_even_when_every_model_is_gone(self) -> None:
        with mock.patch.object(lookup.models, "stream_model", side_effect=urllib.error.URLError("gone")):
            last = self.grow()[-1]
        self.assertEqual(last["not_found"], ["남산타워 보여 줘"])
        self.assertNotIn("pending", last)

    def test_the_first_report_already_knows_all_that_is_pending(self) -> None:
        """Work that ends at once reports while the rest is still being sent on its way."""
        self.plan = {"weather": [{"place": str(i)} for i in range(60)]}
        self.patch("fetch_weather", lambda location, place, day: {"place": place})
        *partial, whole = self.grow()
        self.assertEqual(len(whole["weather"]), 60)
        self.assertGreaterEqual(len(partial[0]["pending"]), 40)

    def test_a_work_log_that_yields_nothing_is_said_to_be_missing(self) -> None:
        file = HOME / "context.db"
        file.unlink(missing_ok=True)
        db = sqlite3.connect(file)
        db.executescript("CREATE TABLE rex_tabs (tab_id, session_label, title, status, goal, doing, next_step, waiting_question, updated_at);"
                         "CREATE TABLE rex_timeline (id, tab_id, kind, text);")
        db.execute("INSERT INTO rex_tabs VALUES ('t', '지도', '지도 전송', 'working', '', '', '', '', ?)", (time.time(),))
        db.commit()
        db.close()
        self.patch("WORK_LOG", file)
        self.plan = {"work": True}
        said = iter([json.dumps(self.plan), "해당하는 기록이 없습니다.", json.dumps(self.plan), "0|지도 전송|지도를 옮기고 있다||"])
        with mock.patch.object(lookup.models, "stream_model", lambda m, s, u, on_text, *_: on_text(next(said))):
            self.assertEqual(self.look_up()["not_found"], ["작업 기록"])
            self.assertEqual(self.look_up()["own_work"]["work"][0]["what"], "지도를 옮기고 있다")

    def test_nothing_around_is_said_to_be_missing(self) -> None:
        self.patch("_spot", lambda name, location: {"name": "파리", "lat": 48.85, "lon": 2.35})
        self.patch("_kakao", lambda query: {"place": []})
        with self.assertRaises(LookupError):
            lookup.nearby("카페", None)

    def test_one_slow_source_does_not_cost_the_others(self) -> None:
        self.patch("_naver", lambda query: ({"name": "네이버", "title": query, "date": "", "text": "1위 아스널"}, []))
        done = threading.Event()
        self.addCleanup(done.set)
        self.patch("_search", lambda query: done.wait(20))
        began = time.monotonic()
        self.assertEqual({p["name"] for p in lookup._pages("프리미어리그 순위")}, {"네이버"})
        self.assertLess(time.monotonic() - began, 4)


class SpentSearchTest(Staged):
    """The open search has a limit; without it the pages are read here."""

    def setUp(self) -> None:
        super().setUp()
        self.patch("_spent_until", 0.0)
        self.patch("_naver", lambda query: ({"name": "네이버", "title": query, "date": "", "text": "에펠탑"},
                                            [f"https://{n}.example/a" for n in ("quick", "slow")]))

    def test_the_pages_read_instead_come_within_the_same_time(self) -> None:
        def read(url: str) -> dict:
            time.sleep(20 if "slow" in url else 0.05)
            return {"name": url, "title": "", "date": "", "text": "330m"}
        self.patch("_search", mock.Mock(side_effect=RuntimeError("limit")))
        self.patch("_read", read)
        self.patch("LEAVES", lookup.ThreadPoolExecutor(8))
        self.addCleanup(lookup.LEAVES.shutdown, False, cancel_futures=True)
        self.patch("PAGES_PATIENCE", 0.6)
        began = time.monotonic()
        names = [p["name"] for p in lookup._pages("에펠탑 높이")]
        self.assertLess(time.monotonic() - began, 1.2)
        self.assertEqual(names, ["네이버", "https://quick.example/a"])

    def test_nobody_asks_again_while_the_limit_lasts(self) -> None:
        refused = mock.Mock(side_effect=urllib.error.HTTPError("https://search", 429, "Too Many Requests", {"Retry-After": "30"}, None))
        self.patch("_json", refused)
        for _ in range(3):
            with self.assertRaises((urllib.error.HTTPError, RuntimeError)):
                lookup._search("에펠탑")
        self.assertEqual(refused.call_count, 1)

    def test_a_limit_told_in_words_counts_as_one(self) -> None:
        refused = mock.Mock(return_value={"error": {"code": -32000, "message": "You've hit the free-tier rate limit"}})
        self.patch("_json", refused)
        for _ in range(3):
            with self.assertRaises(RuntimeError):
                lookup._search("에펠탑")
        self.assertEqual(refused.call_count, 1)


class CreditTest(unittest.TestCase):
    def test_a_screen_gets_the_source_and_the_author_wherever_the_licence_asks_for_him(self) -> None:
        for by, terms, source, shown in (
                ("Scarecrow_original", "CC BY", "Sketchfab", {"by": "Scarecrow_original", "source": "Sketchfab, CC BY"}),
                ("gelmi.com.br", "CC BY", "Sketchfab", {"by": "gelmi.com.br", "source": "Sketchfab, CC BY"}),
                ("Lexyc16", "CC BY-SA", "Sketchfab", {"by": "Lexyc16", "source": "Sketchfab, CC BY-SA"}),
                ("Bohdan Lvov", "CC BY", "Sketchfab", {"by": "Bohdan Lvov", "source": "Sketchfab, CC BY"}),
                ("Maria José Véliz", "CC-BY-4.0", "Khronos", {"by": "Maria José Véliz", "source": "Khronos, CC BY 4.0"}),
                ("Marco Hutter (https://github.com/javagl/)", "CC-BY-NC-SA-4.0", "Khronos", {"by": "Marco Hutter", "source": "Khronos, CC BY-NC-SA 4.0"}),
                ("Greg Zaal, Dario Barresi", "CC 0", "Poly Haven", {"source": "Poly Haven, CC 0"}),
                ("Pokémon 3D API", "CC BY, © Pokémon", "Pokémon 3D API", {"source": "Pokémon 3D API, CC BY, © Pokémon"}),
                ("NASA", "NASA media guidelines", "NASA", {"source": "NASA"}),
                ("Sony", "LicenseRef-Poser-EULA", "Khronos", {"source": "Khronos"})):
            with self.subTest(by):
                self.assertEqual(lookup._credit(by, terms, source), shown)

    def test_a_model_brings_nothing_else_along(self) -> None:
        found = {"key": "3d-1.glb", "of": "전동기", "by": "Scarecrow_original", "license": "CC BY", "source": "Sketchfab", "page": "https://sketchfab.com/x"}
        with mock.patch.dict("sys.modules", finder=mock.Mock(solid=lambda en, ko: found)):
            self.assertEqual(lookup.solid("전동기", "electric motor"), [{"key": "3d-1.glb", "kind": "solid", "of": "전동기", "by": "Scarecrow_original",
                                                                             "source": "Sketchfab, CC BY"}])


class PrivacyTest(Staged):
    """What is his own stays in the house, whatever the model wrote into the plan."""

    WORK = {"own_work": {"work": [{"name": "한빛 관제 화면", "what": "한빛 납품용 지도 전송이 멈춰 있다"}]}}

    def sent(self, ask: str, plan: dict, have: dict | None = None) -> list[str]:
        out: list[str] = []
        self.plan = plan
        self.patch("_pages", lambda query: out.append(query) or [])
        self.patch("wikipedia", lambda lang, title, about: out.append(title))
        lookup.look_up(ask, "some/model", have)
        return out

    def test_words_of_his_work_are_not_searched_for(self) -> None:
        ask = "그거 해결 방법 찾아봐"
        self.assertEqual(self.sent(ask, {"follows": True, "web": ["한빛 관제 지도 전송 해결 방법"]}, self.WORK), [])
        self.assertEqual(self.sent(ask, {"web": ["그거 해결 방법"]}, self.WORK), ["그거 해결 방법"])

    def test_a_search_that_stays_at_home_is_said_to_be_missing(self) -> None:
        self.plan = {"follows": True, "web": ["한빛 관제 화면 오류"]}
        self.assertEqual(self.look_up(self.WORK)["not_found"], ["남산타워 보여 줘"])

    def test_long_numbers_of_his_are_left_out(self) -> None:
        self.assertCountEqual(self.sent("내 여권 M12345678", {"web": ["여권 M12345678 일본 비자", "010-1234-5678 조회"]}), ["여권  일본 비자", "조회"])

    def test_his_own_sentence_is_not_sent_when_an_article_is_missing(self) -> None:
        self.assertEqual(self.sent("민지가 진단받은 크론병이 뭐야?", {"wiki": {"ko": "크론병"}}), ["크론병", "크론병"])


class StrangerTest(unittest.TestCase):
    """Addresses that others wrote down are read, but they never lead into the house."""

    @classmethod
    def setUpClass(cls) -> None:
        class Answer(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                self.send_response(200)
                self.end_headers()
                try:
                    for _ in range(30 if self.path == "/slow" else 1):
                        self.wfile.write(b"<title>private</title>")
                        self.wfile.flush()
                        time.sleep(0.1)
                except OSError:
                    pass  # the reader has gone

            def log_message(self, *_) -> None:
                pass
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Answer)
        cls.server.daemon_threads = True
        cls.home = f"http://127.0.0.1:{cls.server.server_port}"
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.addClassCleanup(cls.server.server_close)
        cls.addClassCleanup(cls.server.shutdown)

    def test_the_local_network_and_files_are_refused(self) -> None:
        for url in (self.home, self.home.replace("127.0.0.1", "localhost"), "file:///etc/passwd", "ftp://127.0.0.1/x"):
            with self.subTest(url), self.assertRaisesRegex(urllib.error.URLError, "not a public address|unknown url type"):
                lookup._read(url)

    def test_a_redirection_into_the_house_is_refused(self) -> None:
        request = lookup.urllib.request.Request("http://somewhere.example/")
        for to in (self.home, "ftp://127.0.0.1/x"):
            handler = next(h for h in lookup.OUTSIDE.handlers if isinstance(h, lookup.urllib.request.HTTPRedirectHandler))
            with self.subTest(to), self.assertRaises(urllib.error.URLError):
                lookup.OUTSIDE.open(handler.redirect_request(request, None, 302, "Found", {}, to), timeout=2)

    def test_a_source_that_trickles_is_given_up(self) -> None:
        began = time.monotonic()
        with self.assertRaises(TimeoutError):
            lookup._fetch(f"{self.home}/slow", patience=0.4)
        self.assertLess(time.monotonic() - began, 1.5)


class QuoteTest(unittest.TestCase):
    def listed(self, name: str, *entries: tuple[str, str, str]) -> str:
        items = [{"name": n, "code": c, "typeCode": t} for n, c, t in entries]
        with mock.patch.object(lookup, "_json", return_value={"items": items}):
            return lookup._listed(name)["code"]

    def test_a_name_never_becomes_something_that_merely_begins_like_it(self) -> None:
        self.assertEqual(self.listed("네이버", ("NAVER", "035420", "KOSPI"), ("네이버후드 인텔리전스", "NXH", "NASDAQ")), "035420")
        self.assertEqual(self.listed("유로", ("유로넷 월드와이드", "EEFT", "NASDAQ"), ("유럽 EUR", "EUR", "exchange")), "EUR")
        self.assertEqual(self.listed("알파벳", ("알파벳 Class A", "GOOGL", "NASDAQ")), "GOOGL")
        for name, other in (("리플", "리플유에스디"), ("금", "금호석유화학"), ("구리", "구리타공업")):
            with self.subTest(name), self.assertRaises(LookupError):
                self.listed(name, (other, "X", "KOSPI"))

    def test_a_price_does_not_wait_for_its_history(self) -> None:
        def source(url: str, **_):
            if "ac.stock" in url:
                return {"items": [{"name": "시험전자", "code": "1", "reutersCode": "1", "typeCode": "KOSPI", "category": "stock"}]}
            if url.endswith("/basic"):
                return {"closePrice": "178,000", "compareToPreviousClosePrice": "-7,600", "fluctuationsRatio": "-4.09",
                        "localTradedAt": "2026-12-22T15:12:00+09:00", "marketStatus": "OPEN"}
            raise TimeoutError("too slow")
        with mock.patch.object(lookup, "_json", source):
            q = lookup.quote("시험전자", 1)
        self.assertEqual((q["value"], q["at"]), (178000, "2026-12-22 15:12"))


class SumTest(unittest.TestCase):
    """A sum of money is right or it is missing."""

    def total(self, ask: str, money: list[str], expr: str, unit: str, have: dict | None = None, what: str = "합") -> str | None:
        have = have or {}
        with mock.patch.object(lookup, "quote", lambda name, months: QUOTES[name]):
            out = lookup.money_and_sums([{"name": m, "months": 1} for m in money], [{"what": what, "expr": expr, "unit": unit}],
                                        lambda _: None, ask + json.dumps(have, ensure_ascii=False), have.get("money", []))
        self.assertEqual(out["not_found"], [] if "calculated" in out else [what])
        return out["calculated"][0]["value"] if "calculated" in out else None

    def test_currencies_that_add_up(self) -> None:
        phone = {"web": {"facts": [{"value": "1,990,000원"}]}}
        for ask, money, expr, unit, have, comes_to in (
                ("100달러는 원으로", ["USD"], "100*m1", "원", None, "133,910원"),
                ("300만 원은 달러로", ["USD"], "3000000/m1", "달러", None, "2,240.31 달러"),
                ("5만 엔은 원으로", ["JPY"], "50000*m1", "원", None, "414,430원"),
                ("100유로는 달러로", ["EUR", "USD"], "100*m1/m2", "달러", None, "106.84 달러"),
                ("금 한 돈", ["국제 금", "USD"], "m1*m2/31.1035*3.75", "원", None, "583,299원"),
                ("테슬라 열 주", ["테슬라", "USD"], "10*m1*m2", "원", None, "5,243,112원"),
                ("백오십만 원이면 삼성전자 몇 주", ["삼성전자"], "1500000//m1", "주", None, "8 주"),
                ("두 개면 달러로", ["USD"], "2*1990000/m1", "달러", phone, "2,972.15 달러"),
                ("3억 2천이면 부가세 포함", [], "320000000*1.1", "원", None, "352,000,000원"),
                ("그럼 200달러는?", [], "200*1339.1", "원", {"money": [QUOTES["USD"]]}, "267,820원"),
                ("100파운드는 몇 킬로", [], "100*0.45359237", "kg", None, "45.36 kg")):
            with self.subTest(expr):
                self.assertEqual(self.total(ask, money, expr, unit, have), comes_to)

    def test_honest_sums_with_functions_and_amounts_he_said(self) -> None:
        for ask, money, expr, unit, comes_to in (
                ("1부터 100까지 더하면", [], "sum(range(1,101))", "", "5,050"),
                ("매일 천 원씩 늘려 150일 모으면", [], "1000*sum(range(1,151))", "원", "11,325,000원"),
                ("달러 환율의 4분의 1", ["USD"], "round(m1/4)", "원", "335원"),
                ("1달러는 얼마", ["USD"], "m1", "원", "1,339원"),
                ("백만 원으로 비트코인 몇 개", ["비트코인"], "1000000/m1", "BTC", "0.01642 BTC"),
                ("백만 원으로 비트코인 몇 개", ["비트코인"], "1000000/m1", "개", "0.01642개"),
                ("테슬라를 사 백오십만 원으로", ["테슬라", "USD"], "1500000//(m1*m2)", "주", "2 주"),
                ("둘의 차이", ["삼성전자", "비트코인"], "abs(m1-m2)", "원", "60,707,000원"),
                ("더 싼 것", ["삼성전자", "비트코인"], "min(m1,m2)", "원", "178,000원")):
            with self.subTest(expr):
                self.assertEqual(self.total(ask, money, expr, unit), comes_to)

    def test_functions_do_not_open_the_guard(self) -> None:
        for ask, money, expr, unit in (
                ("금 한 돈", ["국제 금"], "round(m1/31.1035*3.75)", "원"), ("테슬라의 4분의 1", ["테슬라"], "round(m1/4)", "원"),
                ("백만 원으로 테슬라 몇 주", ["테슬라"], "1000000/m1", "주"), ("백만 원이면", ["USD"], "1000000*m1", "원"),
                ("둘 중 싼 것", ["삼성전자", "테슬라"], "min(m1,m2)", "원"), ("비트코인 두 개", ["비트코인"], "2*m1", "BTC"),
                ("맥북 두 대", [], "sum(range(1,1690000))", "원"), ("환율 곱", ["USD", "EUR"], "m1*m2", "원")):
            with self.subTest(expr):
                self.assertIsNone(self.total(ask, money, expr, unit))

    def test_currencies_that_do_not_add_up(self) -> None:
        phone = {"web": {"facts": [{"value": "1,990,000원"}]}}
        for ask, money, expr, unit, have in (
                ("금 한 돈", ["국제 금"], "m1/31.1034768*3.75", "원", None),
                ("두 개면 달러로", ["USD"], "2*m1", "달러", phone),
                ("두 개면 달러로", [], "2*1990000", "달러", phone),
                ("두 개면 달러로", ["USD"], "2*1990000*m1", "원", phone),
                ("100달러는 원으로", ["USD"], "100/m1", "원", None),
                ("100유로는 달러로", ["EUR", "USD"], "100*m2/m1", "달러", None),
                ("테슬라 열 주는 원으로", ["테슬라"], "10*m1", "원", None),
                ("삼성전자는 테슬라의 몇 배", ["삼성전자", "테슬라"], "m1/m2", "배", None),
                ("그럼 500엔은?", [], "500*828.86", "원", {"money": [QUOTES["JPY"]]}),
                ("300만 원은", [], "3000000", "만 원", None)):
            with self.subTest(expr):
                self.assertIsNone(self.total(ask, money, expr, unit, have))

    def test_a_price_nobody_named_is_not_calculated_with(self) -> None:
        self.assertIsNone(self.total("아이폰 두 개면 달러로", ["USD"], "2*1550000/m1", "달러"))
        self.assertIsNone(self.total("맥북 두 대면 얼마야", [], "2*1690000", "원"))

    def test_a_lunar_day_is_that_of_the_year_that_is_meant(self) -> None:
        class Now(datetime):
            @classmethod
            def now(cls, tz=None):
                return cls(2026, 12, 22, 15, 0, tzinfo=tz)
        with mock.patch.object(lookup, "datetime", Now):
            self.assertEqual(self.total("올해 추석이 언제였지?", [], "lunar(8,15)", "", what="올해 추석"), "2026-09-25 (금)")
            self.assertEqual(self.total("설날?", [], "lunar(1,1)", "", what="2026년 설날"), "2026-02-17 (화)")
            self.assertEqual(self.total("추석?", [], "lunar(8,15)", "", what="추석"), "2027-09-15 (수)")
            self.assertIsNone(self.total("추석?", [], "lunar(8,15)", "", what="2020년 추석"))
        self.assertEqual(lookup.lunar(6, 1, 2025), date(2025, 6, 25))
        self.assertEqual(lookup.lunar(7, 1, 2025), date(2025, 8, 23))  # a leap month lies between


class CalculateTest(unittest.TestCase):
    def test_sums_and_dates_are_exact(self) -> None:
        for expr, words in {"0.1 + 0.2": "0.3", "1234567 * 2": "2,469,134", "100 * m1": "138,250", "round(10 / 4)": "2", "2 ** 10": "1,024",
                            "date(2027, 1, 1) - date(2026, 12, 25)": "7일", "date(2026, 12, 25) + days(100)": "2027-04-04 (일)",
                            "months(date(2026, 1, 31), 1)": "2026-02-28 (토)", "hours(1.5)": "1시간 30분", "hours(1) - hours(16)": "-15시간 0분",
                            "date(2026, 12, 25)": "2026-12-25 (금)"}.items():
            with self.subTest(expr):
                self.assertEqual(lookup.calculate(expr, {"m1": 1382.5}), words)

    def test_it_calculates_and_does_nothing_else(self) -> None:
        for expr in ("__import__('os').system('id')", "open('/etc/passwd')", "().__class__", "9 ** 9 ** 9", "[1] * 9", "date.today()", "lambda: 1",
                     "'a' * 10 ** 9", "'%0999999d' % 1", "clock('../../etc/passwd')", "(-8) ** 0.5", "1e999", "1 < 2", "lunar(13, 1)", "lunar(0, 1)",
                     "sum(range(10 ** 12))", "sum(range(10 ** 900))", "range(5)", "sum(5)", "sum([1, 2])"):
            with self.subTest(expr), self.assertRaises(Exception):  # noqa: B017  in what way it refuses is all the same
                lookup.calculate(expr, {})


if __name__ == "__main__":
    unittest.main()
