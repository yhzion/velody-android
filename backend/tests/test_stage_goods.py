"""What the web tells of things that are sold is shown by their true photos, without their background; pictures are painted only for ideas."""
import asyncio
import unittest
from unittest import mock

from PIL import Image
from test_stage_lookup import PHOTO, Staged
from test_stage_sandbox import StageTest, common, lookup, painter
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

    def test_the_photo_itself_when_no_thing_is_found_or_the_painter_is_away(self) -> None:
        self.assertEqual(self.cut_by((0, 0, 1, 1)), "thing.jpg")
        self.assertEqual(painter.cut("thing.jpg"), "thing.jpg")  # nobody answers
        self.assertEqual(list(common.MATERIALS.glob("cut-real-*")), [])

    def test_a_photo_that_is_cut_out_already_is_left_alone(self) -> None:
        Image.new("RGBA", (40, 30), (255, 0, 0, 0)).save(common.MATERIALS / "clear.png")
        with mock.patch.object(painter, "order") as order:
            self.assertEqual(painter.cut("clear.png"), "clear.png")
        order.assert_not_called()


class LookUpTest(Staged):
    def setUp(self) -> None:
        super().setUp()
        self.patch("_pages", lambda query: [{"title": "", "date": "", **PAGE}])
        self.patch("photos", lambda ko, en: [{"key": f"{ko}.jpg", "kind": "photo", "of": ko or en, "source": "etnews.com"}])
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

    def test_other_matters_are_as_before(self) -> None:
        self.plan = {"see": {"ko": "남산서울타워"}, "web": ["남산타워 입장료"]}
        self.digest = "P|에어팟 프로 3|1\nF|가격|369,000원|||1"
        data = self.look_up({"goods": ["에어팟 프로 3"], "asked": ["에어팟"]})
        self.assertEqual([m["key"] for m in data["materials"]], ["남산서울타워.jpg"])
        self.assertNotIn("goods", data)

    def test_a_product_without_a_photo_is_not_reported_as_missing(self) -> None:
        self.patch("photos", lambda ko, en: [])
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

    def answer(self, data: dict) -> streams.Answer:
        """An answer whose every hand tries to paint."""
        async def speak(who):
            part = who.id.split("-")[-1]
            yield {"light": '<cue id="scene" op="scene" lead="0 0 1 .3" main="0 .4 1 .4"></cue><cue op="hand" id="main">the earbud</cue>'
                            '<cue op="hand" id="world">a calm room</cue>',
                   "open": '<cue id="lead">이거예요</cue>', "more": ""}.get(part, f'<cue id="{part.rstrip("+")}">{self.PAINTED}</cue>')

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
        with mock.patch.object(painter, "picture", return_value="pic-0.webp"):
            a = self.answer({"web": {"facts": []}, "materials": [{**PHOTO, "kind": "photo"}]})
        self.assertIn(PHOTO["key"], a.now["thing"])
        self.assertNotIn("main", a.now)

    def test_an_idea_is_painted(self) -> None:
        with mock.patch.object(painter, "picture", return_value="pic-0.webp") as picture:
            a = self.answer({"web": {"facts": []}})
        picture.assert_called()
        self.assertIn("pic-0.webp", a.now["main"])


if __name__ == "__main__":
    unittest.main()
