import asyncio
import json
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

BACKEND = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import test_stage_sandbox  # noqa: F401 (first: the stage gets an empty home and not the live one)
import cards
import finder
from support_store import Store
from waits import settled

PHOTOS = [{"key": "a.jpg", "of": "가", "source": "위키백과"}, {"key": "b.jpg", "of": "나", "source": "Commons"}]
SUPPORT_STATE = {"on": True, "listening": False, "situation": "", "label": "", "hint": "", "record": "",
                 "situations": {"worship": "예배", "meeting": "회의", "lecture": "강의",
                                "singing": "노래하는 자리", "driving": "차 안", "talk": "대화"}}


class FormTest(unittest.TestCase):
    def test_only_pictures_that_there_are(self):
        card = cards.formed({"form": "gallery", "title": "둘", "text": "두 가지예요.", "photos": [2, 9, 2, "1", 1]}, PHOTOS)
        self.assertEqual([p["key"] for p in card["photos"]], ["b.jpg", "a.jpg"])
        self.assertEqual(cards.formed({"form": "gallery", "title": "하나", "text": "하나예요.", "photos": [1]}, PHOTOS)["form"], "photo")
        self.assertEqual(cards.formed({"form": "photo", "title": "없음", "text": "그림이 없어요.", "photos": [7]}, PHOTOS)["form"], "word")

    def test_a_form_that_lacks_its_heart_is_a_plain_text(self):
        for raw in ({"form": "facts", "facts": [["가격"], "x"]}, {"form": "list", "items": ["", None]}, {"form": "number", "number": ""},
                    {"form": "compare", "sides": [{"name": "가", "points": ["나"]}]}, {"form": "compare", "sides": [{"name": "가", "points": ["나"]}, {"name": "다", "points": []}]}):
            self.assertEqual(cards.formed({"title": "제목", "text": "글이에요.", **raw}, [])["form"], "word", raw)

    def test_nothing_to_show_is_no_card(self):
        for raw in ({}, {"form": "none"}, {"form": "word", "title": "제목"}, {"form": "word", "text": "제목이 없어요."}, {"form": "<b>"}):
            self.assertIsNone(cards.formed(raw, []), raw)

    def test_a_source_must_stand_in_the_facts(self):
        raw = {"form": "word", "title": "가", "text": "나예요.", "source": "한국은행, 지어낸 곳"}
        self.assertEqual(cards.formed(raw, [], '{"web": "한국은행"}')["source"], "한국은행")

    def test_what_is_too_long_ends_with_a_word(self):
        text = cards.formed({"form": "word", "title": "가", "text": "낱말 " * 80}, [])["text"]
        self.assertLessEqual(len(text), 160)
        self.assertTrue(text.endswith("낱말…"))

    def test_how_long_it_lies_there(self):
        word = {"form": "word", "title": "RAG", "text": "찾은 글로 답하는 방법이에요."}
        self.assertTrue(8.0 <= cards.life(word, False) < 10.0)
        self.assertEqual(cards.life({**word, "text": "가" * 160}, False), 20.0)
        self.assertEqual(cards.life(word, True), 45.0)
        self.assertEqual(cards.life({"form": "scripture"}, True), 600.0)
        self.assertIsNone(cards.life(cards.plain({"kind": "repair", "title": "고쳐도 될까요?", "buttons": [{"label": "네"}]}), False, "repair"))

    def test_verses_keep_their_numbers(self):
        form = cards.plain({"kind": "scripture", "title": "시편 23편", "text": "1 여호와는 나의 목자시니\n2 그가 나를 푸른 초장에", "source": "개역한글"})
        self.assertEqual(form["verses"], [["1", "여호와는 나의 목자시니"], ["2", "그가 나를 푸른 초장에"]])


class HymnTest(unittest.TestCase):
    def test_another_number_is_never_looked_at(self):
        shown = [{"url": f"u{n}", "thumb": "t", "title": title, "source": "블로그"} for n, title in enumerate(("새찬송가 31장", "찬송가 1310장", "새찬송가 310장 악보"))]
        with mock.patch.object(finder, "naver", return_value=shown), mock.patch.object(finder, "arrived", lambda jobs, patience: [finder.Image.new("RGB", (9, 9)) for _ in jobs]), \
                mock.patch.object(finder, "ask", return_value={"best": [2, 1]}) as asked, mock.patch.object(finder, "keep_photo", lambda photo: photo["url"] + ".jpg"):
            self.assertEqual(cards.sheet_music(310), {"key": "u2.jpg", "of": "찬송가 310장", "source": "블로그"})
        self.assertNotIn("1310", asked.call_args.args[0])

    def test_naver_results_are_read_whatever_stands_around_them(self):
        one = {"type": "image", "link": "https://blog.naver.com/x", "source": "웹", "title": "<b>새찬송가</b> &amp; 310장", "originalUrl": "http://a/b.jpg", "thumb": "http://t"}
        page = 'x={"items":[' + json.dumps(one, ensure_ascii=False) + ',{"type":"image","broken":' + json.dumps({"type": "image", "title": "no picture"})
        with mock.patch.object(finder, "fetch", return_value=page.encode()):
            self.assertEqual(finder.naver("x"), [{"url": "http://a/b.jpg", "thumb": "http://t", "title": "새찬송가 & 310장", "source": "blog.naver.com"}])


class Page:
    def __init__(self):
        self.got = []


class Phone:
    """As much of a session as a table needs."""

    def __init__(self):
        self.device, self.pages, self.told, self.tasks = "p", [Page()], [], []

    async def _pass_on(self, page, msg):
        page.got.append(json.loads(json.dumps(msg)))
        return True

    async def tell(self, msg):
        self.told.append(msg)

    def spawn(self, work):
        self.tasks.append(asyncio.ensure_future(work))


class TableTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.store = Store(Path(folder.name) / "s.db")
        self.record = self.store.begin("p", 1.0)
        self.store.line(self.record, 1.0, "이게 뭐야")
        self.phone = Phone()
        self.table = cards.Table(self.phone)
        patched = mock.patch.object(cards, "store", lambda: self.store)
        patched.start()
        self.addCleanup(patched.stop)

    def card(self, **more):
        card = {"id": "c", "at": 1.0, "kind": "term", "title": "RAG", "text": "", "ask": "RAG가 뭐야?", "search": True, "asked": False, "said": [], **more}
        self.store.card(self.record, card)
        return card

    async def put(self, card, facts=None, form=None):
        def look_up(*args):
            if isinstance(facts, Exception):
                raise facts
            return facts or {}

        with mock.patch.object(cards.lookup, "look_up", look_up), mock.patch.object(cards.models, "complete", return_value=json.dumps(form or {"form": "none"})):
            await self.table.put(card, "m")
        return self.phone.pages[-1].got

    @property
    def kept(self):
        return self.store.record(self.record)["cards"]

    async def test_the_log_tells_whether_a_card_was_sent_to_a_page_and_names_no_word_of_it(self):
        import director

        class Line:
            gone = False

            async def send(line, raw):
                if line.gone:
                    raise director.ConnectionClosed(None, None)

        line, form = Line(), {"form": "word", "title": "비밀 이야기", "text": ""}
        self.phone._pass_on, self.phone.pages = director.Session._pass_on, [line]
        with self.assertLogs("cards", "INFO") as logs:
            await self.table.lay({"id": "c1", "kind": "term"}, form, True)
            line.gone = True
            await self.table.lay({"id": "c2", "kind": "point"}, form, False)
            self.phone.pages.clear()
            await self.table.lay({"id": "c3", "kind": "point"}, form, False)
        self.assertEqual([record.getMessage() for record in logs.records],
                         ["card c1 term laid as word, still looked up: sent to the page", "card c2 point laid as word: the page did not take it", "card c3 point laid as word: no page is open"])

    async def test_what_nobody_has_asked_for_comes_when_it_is_confirmed(self):
        got = await self.put(self.card(text="찾은 글로 답해요."), facts={"web": ["RAG"]}, form={"source": "RAG", "form": "facts", "title": "RAG", "facts": [["뜻", "검색증강생성"]]})
        self.assertEqual([(m["pending"], m["form"]["form"]) for m in got], [(False, "facts")])
        self.assertEqual(self.kept[0]["form"]["facts"], [["뜻", "검색증강생성"]])

    async def test_a_card_nobody_asked_for_comes_only_with_something_in_it(self):
        self.assertEqual(await self.put(self.card()), [])
        self.assertEqual(self.kept, [])

    async def test_what_could_not_be_confirmed_says_so_or_does_not_come(self):
        for n, (facts, form) in enumerate(((OSError("away"), {"form": "none"}), ({"summary": "다른 이야기"}, {"form": "none"}), (OSError("away"), {"form": "word", "title": "RAG", "text": "모델이 아는 뜻이에요."}),
                                             ({"asked": "RAG가 뭐야?", "now": "10:40", "not_found": ["RAG"]}, {"form": "word", "title": "RAG", "text": "모델이 아는 뜻이에요."}))):
            self.assertEqual(await self.put(self.card(id=f"n{n}", text="찾은 글로 답해요."), facts=facts, form=form), [])
            self.assertEqual(self.kept, [])
        for n, (facts, form) in enumerate(((OSError("away"), {"form": "none"}), ({"asked": "RAG가 뭐야?"}, {"form": "word", "title": "RAG", "text": "모델이 아는 뜻이에요."}))):
            got = await self.put(self.card(id=f"a{n}", asked=True, text="찾은 글로 답해요."), facts=facts, form=form)
            self.assertEqual((got[-1]["pending"], got[-1]["form"]["source"]), (False, cards.UNCHECKED), (facts, form))
        got = await self.put(self.card(text="찾은 글로 답해요."), facts={"summary": "RAG는 검색증강생성"}, form={"form": "word", "title": "RAG", "text": "검색한 글로 답하는 방법이에요."})
        self.assertNotIn(cards.UNCHECKED, got[-1]["form"]["source"])

    async def test_who_has_asked_sees_at_once_that_he_was_heard_but_no_guess(self):
        got = await self.put(self.card(asked=True, text="찾은 글로 답해요."), facts={"web": ["RAG"]}, form={"source": "RAG", "form": "word", "title": "RAG", "text": "검색한 글로 답해요."})
        self.assertEqual([(m["pending"], m["form"]["text"]) for m in got], [(True, ""), (False, "검색한 글로 답해요.")])

    async def test_what_is_known_by_its_name_needs_no_plan(self):
        named = {"now": "2026-12-25", "web": [{"name": "kbs.co.kr", "text": "RAG는 검색증강생성"}]}
        form = {"form": "word", "title": "RAG", "text": "검색한 글로 답해요.", "source": "kbs.co.kr"}
        with mock.patch.object(cards.lookup, "named", return_value=named) as asked:
            got = await self.put(self.card(query="RAG 인공지능", wiki={"en": "RAG"}), facts=AssertionError("planned all the same"), form=form)
        self.assertEqual(asked.call_args.args, ("RAG 인공지능", {"en": "RAG"}, "RAG가 뭐야?"))
        self.assertEqual([(m["form"]["text"], m["form"]["source"]) for m in got], [("검색한 글로 답해요.", "kbs.co.kr")])

    async def test_what_stands_in_none_of_the_texts_is_not_confirmed(self):
        """The model names no source: it has written from memory. It is looked up the long way, and when that finds nothing either the card does not come."""
        named, form = {"web": [{"name": "aehobak.com", "text": "애호박"}]}, {"form": "word", "title": "RAG", "text": "모델이 아는 뜻이에요.", "source": ""}
        with mock.patch.object(cards.lookup, "named", return_value=named):
            self.assertEqual(await self.put(self.card(id="n", query="RAG"), facts={"web": {"facts": []}, "encyclopedia": {"text": "다른 것"}}, form=form), [])
            got = await self.put(self.card(id="a", query="RAG", asked=True), facts={"encyclopedia": {"text": "다른 것"}}, form=form)
            self.assertEqual(got[-1]["form"]["source"], cards.UNCHECKED)
            got = await self.put(self.card(id="w", query="", ask="내일 비 와?"), facts={"weather": {"sky": "비"}}, form=form)
        self.assertEqual(got[-1]["form"]["source"], "", "the weather is no text in which the answer has to be found")

    async def test_a_sum_is_worked_out_by_the_program_from_what_was_said(self):
        def card(id, expr, said, unit="원", **more):
            return self.card(id=id, kind="number", title="식비", search=False, sum={"expr": expr, "unit": unit}, said=[said], **more)

        got = await self.put(card("a", "12000*25", "만 이천 원에 스물다섯 명이면 얼마야?", asked=True))
        self.assertEqual([(m["form"]["number"], m["form"]["unit"], m["form"]["text"], m["pending"]) for m in got], [("300,000", "원", "12,000 × 25", False)])
        got = await self.put(card("b", "0.98^5*100", "구십팔 프로씩 다섯 번이면 전체 몇 프로지", "%"))
        self.assertEqual((got[-1]["form"]["number"], got[-1]["form"]["text"]), ("90.39", "0.98^5 × 100"))
        before = len(got)
        await self.put(card("c", "12000*25", "만 이천 원씩 스물다섯 명이니까 삼십만 원이네"))
        self.assertEqual(len(got), before, "they have worked it out right themselves")

    async def test_a_sum_of_figures_that_nobody_said_is_looked_up(self):
        card = self.card(kind="number", asked=True, title="식비", search=False, sum={"expr": "20000*25", "unit": "원"}, said=["만 이천 원에 스물다섯 명이면 얼마야?"])
        got = await self.put(card, facts={"calculated": [{"what": "식비", "value": "300,000원"}]}, form={"form": "number", "title": "식비", "number": "300,000", "unit": "원"})
        self.assertEqual([(m["pending"], m["form"].get("number")) for m in got], [(True, None), (False, "300,000")])

    async def test_nobody_waits_for_a_picture(self):
        """The words come as soon as they are confirmed. The picture follows, and a card he has kept meanwhile stays kept."""
        def photos(*args):
            time.sleep(0.3)
            return [{"key": "p.jpg", "of": "RAG", "source": "Commons"}]

        async def keeps():
            async with asyncio.timeout(5):
                while not self.phone.pages[-1].got:
                    await asyncio.sleep(0.01)
            await self.table.touched(self.phone.pages[-1], {"type": "card", "id": "c", "do": "kept"})

        keeping = asyncio.ensure_future(keeps())
        with mock.patch.object(cards.finder, "photos", photos):
            got = await self.put(self.card(see={"en": "RAG", "ko": ""}), facts={"web": ["RAG"]}, form={"source": "RAG", "form": "facts", "title": "RAG", "text": "검색한 글로 답해요.", "facts": [["뜻", "검색증강생성"]]})
        await keeping
        self.assertEqual([(m["form"]["form"], m["form"]["facts"], m["life"] is None) for m in got], [("photo", [["뜻", "검색증강생성"]], False), ("photo", [["뜻", "검색증강생성"]], True)])
        self.assertEqual([len(m["form"]["photos"]) for m in got], [0, 1])
        self.assertEqual(self.kept[0]["form"]["photos"], [{"key": "p.jpg", "of": "RAG"}])

    async def test_a_figure_in_its_own_form_has_no_room_for_a_picture(self):
        with mock.patch.object(cards.finder, "photos", lambda *args: [{"key": "p.jpg"}]):
            got = await self.put(self.card(see={"en": "RAG", "ko": ""}), facts={"web": ["RAG"]}, form={"source": "RAG", "form": "number", "title": "RAG", "number": "1988", "unit": "년"})
        self.assertEqual(got[-1]["form"]["form"], "number")

    async def test_what_needs_no_look_up_is_there_at_once(self):
        got = await self.put(self.card(kind="point", text="3월 2일로 정했어요.", search=False))
        self.assertEqual([(m["pending"], m["form"]["text"]) for m in got], [(False, "3월 2일로 정했어요.")])

    async def test_who_has_asked_hears_that_nothing_was_found(self):
        got = await self.put(self.card(asked=True), facts=OSError("away"))
        self.assertIn("찾지 못했어요", got[-1]["form"]["text"])
        self.assertFalse(got[-1]["pending"])

    async def test_put_away_while_it_was_looked_up_it_does_not_come_back(self):
        card = self.card(asked=True, text="짧은 뜻이에요.")
        answer = json.dumps({"form": "word", "title": "RAG", "text": "긴 뜻이에요."})

        def look_up(*args):
            time.sleep(0.2)
            return {}

        with mock.patch.object(cards.lookup, "look_up", look_up), mock.patch.object(cards.models, "complete", return_value=answer):
            putting = asyncio.ensure_future(self.table.put(card, "m"))
            await settled(0.05)
            await self.table.touched(self.phone.pages[0], {"type": "card", "id": "c", "do": "away"})
            await putting
        self.assertEqual(len(self.phone.pages[0].got), 1)
        self.assertEqual((self.kept[0]["outcome"], self.kept[0]["form"]["text"]), ("away", "긴 뜻이에요."))

    async def test_a_page_that_comes_back_finds_what_still_lies_there(self):
        self.table.support(dict(SUPPORT_STATE))
        await self.table.lay(self.card(id="old"), {"form": "word", "title": "가", "text": "나"}, False)
        await self.table.lay(self.card(id="kept"), {"form": "word", "title": "다", "text": "라"}, False)
        await self.table.touched(self.phone.pages[0], {"type": "card", "id": "kept", "do": "kept"})
        self.table.live = {id: (msg, at - 60) for id, (msg, at) in self.table.live.items()}
        back = Page()
        await self.table.arrive(back)
        self.assertEqual([(m["type"], m.get("id")) for m in back.got], [("support", None), ("card", "kept")])

    async def test_a_page_hears_first_whether_anything_may_sound(self):
        """A video on the screen begins by itself, and its sound does not pass the gateway."""
        import director

        class Line(Page):
            async def __aiter__(line):
                yield json.dumps({"type": "hello", "w": 475, "h": 751})

            async def send(line, raw):
                line.got.append(json.loads(raw)["type"])

        phone = director.session("videos")
        self.addCleanup(director.SESSIONS.pop, "videos")
        phone.table.state = dict(SUPPORT_STATE)
        await phone.send({"type": "cue", "stream": "s", "xml": '<cue id="film" layer="art"><figure data-material="yt-x"></figure></cue>'})
        line = Line()
        await director.page_link(line, "videos")
        self.assertEqual(line.got, ["support", "cue"])

    async def test_a_new_passage_takes_the_place_of_the_last(self):
        for id in ("one", "two"):
            await self.table.lay(self.card(id=id, kind="scripture"), {"form": "scripture", "title": id, "verses": []}, False)
        self.assertEqual(list(self.table.live), ["two"])

    async def test_records_of_another_phone_stay_closed(self):
        foreign = self.store.begin("q", 2.0)
        self.store.line(foreign, 2.0, "비밀")
        page = self.phone.pages[0]
        for do in ("open", "forget"):
            await self.table.touched(page, {"type": "records", "do": do, "value": foreign})
            self.assertIsNone(page.got[-1]["record"])
        self.assertIsNotNone(self.store.record(foreign))
        await self.table.touched(page, {"type": "records", "do": "list"})
        self.assertEqual([r["id"] for r in page.got[-1]["records"]], [self.record])

    async def test_a_day_is_shown_with_what_this_phone_heard_in_it_the_first_first(self):
        later = self.store.begin("p", 50000.0)
        self.store.line(later, 50000.0, "저녁에는 책을 읽었습니다")
        foreign = self.store.begin("q", 2.0)
        self.store.line(foreign, 2.0, "비밀")
        self.store.keep_day("p", 0.0, 1, {"title": "하루", "overview": "병원에 다녀왔습니다.", "points": [], "details": [], "next": []}, [self.record])
        page = self.phone.pages[0]
        await self.table.touched(page, {"type": "records", "do": "day", "value": "0"})
        got = page.got[-1]
        self.assertEqual((got["type"], got["value"], got["summary"]["overview"], got["stale"]), ("day", "0", "병원에 다녀왔습니다.", False))
        self.assertEqual([r["id"] for r in got["records"]], [self.record, later])

    async def test_older_records_are_listed_after_the_oldest_one_shown(self):
        older = self.store.begin("p", 0.5)
        self.store.line(older, 0.5, "먼저 한 말")
        page = self.phone.pages[0]
        await self.table.touched(page, {"type": "records", "do": "list", "value": "", "before": 1.0})
        self.assertEqual([r["id"] for r in page.got[-1]["records"]], [older])

    async def test_the_switch_goes_to_the_gateway(self):
        await self.table.touched(self.phone.pages[0], {"type": "support", "do": "off", "value": "메일 보내 줘"})
        self.assertEqual(self.phone.told, [{"type": "support", "device": "p", "do": "off", "value": "메일 보내 줘"}])

    async def test_a_card_he_puts_away_is_told_to_the_gateway(self):
        """It lays the ones he has not put away again after a restart (``Actions._lay_kept``)."""
        for do in ("kept", "away", "read"):
            await self.table.touched(self.phone.pages[0], {"type": "card", "id": "dev-t1", "do": do})
        self.assertEqual(self.phone.told, [{"type": "support", "device": "p", "do": f"card_{do}", "value": "dev-t1"} for do in ("away", "read")])

    async def test_the_queue_is_told_to_the_page_and_found_again_by_one_that_comes_back(self):
        """2026-12-25 07:42: five sub-tasks were made within 107 seconds, and nothing on the screen said what became of his words."""
        pill = {"id": "a", "t": "새 메일", "s": "wait", "p": True}
        self.table.queue([pill])
        await asyncio.sleep(0)
        self.assertEqual(self.phone.pages[-1].got, [{"type": "queue", "jobs": [pill]}])
        back = Page()
        await self.table.arrive(back)
        self.assertEqual([m["type"] for m in back.got], ["queue"])
        self.table.queue([])
        later = Page()
        await self.table.arrive(later)
        self.assertEqual(later.got, [{"type": "queue", "jobs": []}])

    async def test_a_page_that_was_away_when_the_last_job_ended_is_told_that_nothing_waits(self):
        pill = {"id": "a", "t": "새 메일", "s": "run", "p": True}
        self.table.queue([pill])
        await asyncio.sleep(0)
        page = self.phone.pages.pop()
        self.assertEqual(page.got, [{"type": "queue", "jobs": [pill]}])
        self.table.queue([])
        await asyncio.sleep(0)
        self.phone.pages.append(page)
        await self.table.arrive(page)
        self.assertEqual(page.got[-1], {"type": "queue", "jobs": []})

    async def test_the_gateways_word_reaches_the_table_and_the_queue_goes_with_its_last_line(self):
        import director

        class Gateway(Page):
            def __init__(self, *rows):
                super().__init__()
                self.rows = list(rows)

            def __aiter__(self):
                return self

            async def __anext__(self):
                if not self.rows:
                    raise StopAsyncIteration
                return json.dumps(self.rows.pop(0))

            async def send(self, raw):
                self.got.append(json.loads(raw))

        phone = director.session("queue")
        self.addCleanup(director.SESSIONS.pop, "queue", None)

        class Line(Page):
            async def send(self, raw):
                self.got.append(json.loads(raw))

        phone.pages.append(Line())
        pill = {"id": "a", "t": "사진 정리", "s": "run", "p": False}
        with mock.patch.object(director, "CONTROLS", {Page()}), mock.patch.object(director, "session", lambda device: phone):
            await director.control_link(Gateway({"type": "queue", "device": "queue", "jobs": [pill]}))
        await asyncio.sleep(0)
        self.assertEqual((phone.table.jobs, [m["type"] for m in phone.pages[-1].got]), ([pill], ["queue"]))
        with mock.patch.object(director, "CONTROLS", set()), mock.patch.object(director, "session", lambda device: phone):
            await director.control_link(Gateway())
        self.assertEqual(phone.table.jobs, [], "nobody is left to tell what became of the jobs: the queue goes")


if __name__ == "__main__":
    unittest.main()
