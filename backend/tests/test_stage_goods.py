"""What the web tells of things that are sold is shown by their true photos, without their background; pictures are painted only for ideas."""
import asyncio
import unittest
from unittest import mock

from PIL import Image
from test_stage_lookup import PHOTO, Staged
from test_stage_sandbox import StageTest, common, painter
from test_stage_walls import HELLO, SessionCase

import streams

PAGE = {"name": "etnews.com", "text": "올해는 에어팟 프로 3와 갤럭시 버즈4가 잘 팔린다. 에어팟 프로 3는 369,000원이다."}


class CutTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        painter.PAINTED.mkdir(parents=True, exist_ok=True)
        painter.PAINTER_INPUT.mkdir(parents=True, exist_ok=True)
        Image.new("RGB", (40, 30), "red").save(common.MATERIALS / "thing.jpg")
        self.addCleanup(lambda: [f.unlink() for f in common.MATERIALS.glob("cut-real-*")])

    def cut_by(self, box: tuple[int, int, int, int]) -> str:
        """What the painter gives back when it finds the thing in `box`."""
        def develop(pid: str, limit: float) -> dict:
            out = Image.new("RGBA", (40, 30), (255, 0, 0, 0))
            out.paste((255, 0, 0, 255), box)
            out.save(painter.PAINTED / "out.png")
            return {"out": {"images": [{"filename": "out.png"}]}}
        with mock.patch.object(painter, "order", return_value="1"), mock.patch.object(painter, "develop", develop):
            return painter.cut("thing.jpg")

    def test_the_thing_stays_and_its_background_goes(self) -> None:
        key = self.cut_by((10, 5, 30, 25))
        self.assertTrue(key.startswith("cut-real-"), key)
        with Image.open(common.MATERIALS / key) as image:
            self.assertEqual(image.size, (20, 20), "only the thing is left")
        self.assertEqual(list(painter.PAINTER_INPUT.iterdir()), [], "nothing is left behind")

    def test_a_photo_can_still_be_changed_with_all_that_was_on_it(self) -> None:
        """The image model sees no transparency: under it lies the photo, not a grid of flat blocks."""
        def develop(pid: str, limit: float) -> dict:
            out = Image.new("RGBA", (400, 300), (0, 250, 0, 0))
            for y in range(0, 300, 8):
                out.paste((0, 50, 0, 0), (0, y, 400, y + 4))
            for box in ((0, 0, 100, 100), (300, 200, 400, 300)):
                out.paste((200, 0, 0, 255), box)
            out.save(painter.PAINTED / "out.png")
            return {"out": {"images": [{"filename": "out.png"}]}}
        with mock.patch.object(painter, "order", return_value="1"), mock.patch.object(painter, "develop", develop):
            key = painter.cut("thing.jpg")
        with Image.open(common.MATERIALS / key) as image:
            self.assertEqual(image.getpixel((200, 150))[3], 0)
            low, high = image.convert("RGB").crop((150, 120, 250, 180)).getchannel("G").getextrema()
            self.assertGreater(high - low, 100)

    def test_the_photo_itself_when_no_thing_is_found_or_the_painter_is_away(self) -> None:
        self.assertEqual(self.cut_by((0, 0, 1, 1)), "thing.jpg")
        self.assertEqual(painter.cut("thing.jpg"), "thing.jpg")  # nobody answers
        self.assertEqual(list(common.MATERIALS.glob("cut-real-*")), [])

    def test_a_painter_that_does_not_take_the_work_costs_no_more_than_the_photo_may(self) -> None:
        with mock.patch.object(painter.urllib.request, "urlopen", side_effect=TimeoutError) as asked:
            self.assertEqual(painter.cut("thing.jpg", 1.5), "thing.jpg")
        self.assertEqual(asked.call_args.kwargs["timeout"], 1.5)
        with mock.patch.object(painter.urllib.request, "urlopen", side_effect=TimeoutError) as asked, self.assertRaises(TimeoutError):
            painter.develop("1", 1.5)
        self.assertLessEqual(asked.call_args.kwargs["timeout"], 1.5, "nor one that does not say how far it is")

    def test_a_photo_that_is_cut_out_already_is_left_alone(self) -> None:
        Image.new("RGBA", (40, 30), (255, 0, 0, 0)).save(common.MATERIALS / "clear.png")
        with mock.patch.object(painter, "order") as order:
            self.assertEqual(painter.cut("clear.png"), "clear.png")
        order.assert_not_called()


class LookUpTest(Staged):
    def setUp(self) -> None:
        super().setUp()
        self.patch("_pages", lambda query: [{"title": "", "date": "", **PAGE}])
        self.patch("photos", lambda ko, en, free=True, *, product=False: [{"key": f"{'cut-real-' * free}{ko}.jpg", "kind": "photo", "of": ko or en, "source": "etnews.com"}])
        cutting = mock.patch.object(painter, "cut", lambda photo: f"cut-{photo}")
        cutting.start()
        self.addCleanup(cutting.stop)

    def test_a_product_that_is_asked_about_comes_without_its_background(self) -> None:
        self.plan = {"see": {"ko": "에어팟 프로 3", "en": "AirPods Pro 3"}, "web": ["에어팟 프로 3 가격"], "goods": True}
        self.digest = "P|갤럭시 버즈4|1\nF|가격|369,000원|||1"
        data = self.look_up()
        self.assertEqual([m["key"] for m in data["materials"]], ["cut-에어팟 프로 3.jpg"])
        self.assertEqual(data["goods"], ["에어팟 프로 3"], "the one he asked about, not what a page names beside it")

    def test_the_products_that_the_search_names_are_shown_by_their_photos(self) -> None:
        self.plan = {"web": ["무선 이어폰 추천"], "goods": True}
        self.digest = "P|에어팟 프로 3|1\nP|어느 글에도 없는 이어폰|1\nP|갤럭시 버즈4|1\nF|에어팟 가격|369,000원|||1"
        data = self.look_up()
        self.assertEqual(data["goods"], ["에어팟 프로 3", "갤럭시 버즈4"])
        self.assertEqual({m["key"] for m in data["materials"]}, {"cut-에어팟 프로 3.jpg", "cut-갤럭시 버즈4.jpg"})
        self.assertNotIn("not_found", data)

    def test_products_alone_are_an_answer_and_each_is_shown_once(self) -> None:
        self.plan = {"web": ["무선 이어폰 추천"], "goods": True}
        self.digest = "P|에어팟 프로 3|1\nP|에어팟프로3|1"
        data = self.look_up()
        self.assertEqual(data["goods"], ["에어팟 프로 3"])
        self.assertNotIn("not_found", data, "its photo is on the screen")

    def test_other_matters_are_as_before(self) -> None:
        self.plan = {"see": {"ko": "남산서울타워"}, "web": ["남산타워 입장료"]}
        self.digest = "P|에어팟 프로 3|1\nF|가격|369,000원|||1"
        data = self.look_up({"goods": ["에어팟 프로 3"], "asked": ["에어팟"]})
        self.assertEqual([m["key"] for m in data["materials"]], ["cut-real-남산서울타워.jpg"])
        self.assertNotIn("goods", data)

    def test_a_product_without_a_photo_is_not_reported_as_missing(self) -> None:
        self.patch("photos", lambda ko, en, free=True, *, product=False: [])
        self.plan = {"web": ["무선 이어폰 추천"], "goods": True}
        self.digest = "P|에어팟 프로 3|1\nF|가격|369,000원|||1"
        data = self.look_up()
        self.assertNotIn("not_found", data)
        self.assertNotIn("materials", data)

    def test_no_more_than_three_products_however_many_searches_name_them(self) -> None:
        names = ["이어폰 가", "이어폰 나", "이어폰 다", "이어폰 라"]
        self.patch("_pages", lambda query: [{"name": "etnews.com", "title": "", "date": "", "text": ", ".join(names)}])
        self.plan = {"web": ["무선 이어폰 추천", "무선 이어폰 가격"], "goods": True}
        self.digest = "\n".join(f"P|{name}|1" for name in names)
        data = self.look_up()
        self.assertEqual(data["goods"], names[:3])
        self.assertEqual(len(data["materials"]), 3)


class AnswerTest(SessionCase):
    PAINTED = '<figure data-picture="a sleek wireless earbud" data-shape="square"></figure>'

    def answer(self, data: dict, drawn: str = PAINTED) -> streams.Answer:
        """An answer whose every hand tries to paint."""
        async def speak(who):
            part = who.id.split("-")[-1]
            yield {"light": '<cue id="scene" op="scene" lead="0 0 1 .3" main="0 .4 1 .4"></cue><cue op="hand" id="main">the earbud</cue>'
                            '<cue op="hand" id="world">a calm room</cue>',
                   "open": '<cue id="lead">이거예요</cue>', "more": ""}.get(part, f'<cue id="{part.rstrip("+")}">{drawn}</cue>')

        async def day() -> streams.Answer:
            a = streams.Answer("q1", "fake/one", "이어폰 추천해 줘", data, HELLO)
            await a.run()
            return a
        with mock.patch.object(streams.models, "speak", speak):
            return asyncio.run(day())

    def test_products_stand_in_their_true_photos_and_nothing_is_painted(self) -> None:
        names = ["에어팟 프로 3", "갤럭시 버즈4"]
        materials = [{"key": f"cut-real-{n}.webp", "kind": "photo", "of": name, "source": "etnews.com"} for n, name in enumerate(reversed(names))]
        # four rows of one source, two of them amounts that could be charted: neither takes the place of the photos
        facts = [{"what": f"{name} {what}", "value": value, "source": "etnews.com"} for name in names for what, value in (("배터리", "8시간"), ("무게", "5g"))]
        with mock.patch.object(painter, "picture") as picture:
            a = self.answer({"web": {"facts": facts}, "goods": names, "materials": materials})
        picture.assert_not_called()
        thing = a.now["thing"]
        self.assertLess(thing.index("cut-real-1.webp"), thing.index("cut-real-0.webp"), "in the order of their names")
        self.assertNotIn("main", a.now)

    def test_the_true_photo_of_what_the_web_tells_of_is_the_great_picture(self) -> None:
        """Whatever else is known: the great part never tells facts, unless it is a chart or a list."""
        for beside in ({"web": {"facts": []}}, {"news": [{"title": "새 전망대"}]}, {"nearby": [{"name": "찻집"}], "web": {"facts": []}}, {"route": {"minutes": 20}}):
            with self.subTest(beside), mock.patch.object(painter, "picture") as picture:
                a = self.answer({**beside, "materials": [{**PHOTO, "kind": "photo"}]})
                self.assertIn(PHOTO["key"], a.now["thing"])
                self.assertNotIn("main", a.now)
                picture.assert_not_called()

    def test_a_chart_and_a_list_keep_the_great_place(self) -> None:
        row = {"source": "위키", "at": ""}
        for facts in ([{**row, "what": "가 키", "value": "183cm"}, {**row, "what": "나 키", "value": "173cm"}], [{**row, "what": f"{n}위", "value": name} for n, name in enumerate("가나다라", 1)]):
            with self.subTest(facts):
                a = self.answer({"web": {"facts": facts}, "materials": [{**PHOTO, "kind": "photo"}]}, "<p>목록</p>")
                self.assertIn("main", a.now)
                self.assertNotIn("thing", a.now)

    def test_nothing_is_painted_while_a_true_photo_is_on_its_way(self) -> None:
        with mock.patch.object(painter, "picture") as picture:
            self.answer({"web": {"facts": []}, "pending": ["남산서울타워 사진"]})
        picture.assert_not_called()

    def test_a_photo_may_be_changed_unless_it_shows_what_is_sold(self) -> None:
        changed = f'<figure data-material="{PHOTO["key"]}" data-edit="at night"></figure>'
        for goods, times in (({}, True), ({"goods": [PHOTO["of"]]}, False)):
            with self.subTest(goods), mock.patch.object(painter, "edit", return_value="pic-1.webp") as edit:
                self.answer({"web": {"facts": []}, "materials": [{**PHOTO, "kind": "photo"}], **goods}, changed)
                self.assertEqual(edit.called, times)

    def test_an_idea_is_painted(self) -> None:
        with mock.patch.object(painter, "picture", return_value="pic-0.webp") as picture:
            a = self.answer({"web": {"facts": []}})
        picture.assert_called()
        self.assertIn("pic-0.webp", a.now["main"])


if __name__ == "__main__":
    unittest.main()
