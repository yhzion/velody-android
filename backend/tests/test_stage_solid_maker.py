"""The thing in a picture is cut free and made into the thing itself in 3D by a service of its own; without it the picture stays flat."""
import asyncio
import io
import json
import shutil
import threading
import time
import unittest
import urllib.error
from unittest import mock
from urllib.parse import urlsplit

from PIL import Image

from test_stage_sandbox import StageTest, common, lookup, painter
from test_stage_walls import Page, SessionCase

import finder
import solids


def saved(picture: Image.Image, kind: str = "PNG") -> bytes:
    out = io.BytesIO()
    picture.save(out, kind)
    return out.getvalue()


def square_cut_out(width: int = 200) -> Image.Image:
    """A red square in the middle of nothing."""
    picture = Image.new("RGBA", (width, width), (0, 0, 0, 0))
    picture.paste((200, 30, 30, 255), (width // 4, width // 4, 3 * width // 4, 3 * width // 4))
    return picture


class Maker:
    """The service: it takes graphs, and writes what they would give."""

    def __init__(self) -> None:
        self.graphs: list[dict] = []
        self.freed = 0
        self.cut = square_cut_out()
        self.down = False

    def __call__(self, request, timeout=None):
        url = urlsplit(getattr(request, "full_url", request))
        if self.down or f"{url.scheme}://{url.netloc}" != solids.URL:
            raise urllib.error.URLError("nobody there")
        body = json.loads(request.data) if getattr(request, "data", None) else None
        if url.path == "/system_stats":
            return io.BytesIO(b"{}")
        if url.path == "/free":
            self.freed += 1
            return io.BytesIO(b"")
        if url.path == "/prompt":
            graph = body["prompt"]
            self.graphs.append(graph)
            for node in graph.values():
                if node["class_type"] == "LoadImage":
                    assert (solids.HOUSE / "in" / node["inputs"]["image"]).is_file(), "the picture was not handed over"
            return io.BytesIO(json.dumps({"prompt_id": str(len(self.graphs) - 1)}).encode())
        pid = url.path.rsplit("/", 1)[1]
        out = solids.HOUSE / "out"
        out.mkdir(parents=True, exist_ok=True)
        kinds = {node["class_type"] for node in self.graphs[int(pid)].values()}
        if "SaveGLB" in kinds:
            (out / "thing.glb").write_bytes(finder.join_glb({"asset": {"version": "2.0", "extras": {"prompt": "the graph"}}}, b""))
            outputs = {"solid": {"3d": [{"filename": "thing.glb", "subfolder": "", "type": "output"}]}}
        else:
            self.cut.save(out / "cut.png")
            outputs = {"out": {"images": [{"filename": "cut.png", "subfolder": "", "type": "output"}]}}
        return io.BytesIO(json.dumps({pid: {"status": {"status_str": "success"}, "outputs": outputs}}).encode())


class Making(StageTest):
    def setUp(self) -> None:
        super().setUp()
        self.maker = Maker()
        self.internet.side_effect = self.maker
        self.ask = mock.Mock(return_value={"person": False})
        for patch in (mock.patch.object(finder, "ask", self.ask), mock.patch.object(finder, "lighten", lambda raw: raw.read_bytes())):
            patch.start()
            self.addCleanup(patch.stop)
        self.addCleanup(shutil.rmtree, solids.HOUSE, ignore_errors=True)

    def photo(self, name: str, picture: Image.Image | None = None, kind: str = "JPEG") -> str:
        shade = f"#f{name[-5]}f{name[-6]}f8"  # every name another picture, so that no test finds the thing another one made
        (common.MATERIALS / name).write_bytes(saved(picture or Image.new("RGB", (200, 200), shade), kind))
        self.addCleanup((common.MATERIALS / name).unlink, missing_ok=True)
        return name

    def made(self, key: str) -> None:
        for name in (key, key.replace(".glb", ".png")):
            if job := solids.job(common.MATERIALS / name):
                job.result(20)
            self.addCleanup((common.MATERIALS / name).unlink, missing_ok=True)


class MakingTest(Making):
    def test_a_photo_is_cut_free_and_made_into_the_thing_with_a_flat_picture_first(self) -> None:
        key = solids.order(self.photo("aaaaaaaaaaaa.jpg"))
        self.assertRegex(key, r"^3d-[0-9a-f]{12}\.glb$")
        self.made(key)
        with Image.open(common.MATERIALS / key.replace(".glb", ".png")) as poster:
            self.assertEqual((poster.mode, poster.size), ("RGBA", (100, 100)), "cut free and trimmed to the thing")
        tree, _ = finder.split_glb((common.MATERIALS / key).read_bytes())
        self.assertEqual(tree["asset"]["extras"], {"pose": [0, 0]}, "it first stands as the photograph saw it, and the graph stays at home")
        self.assertEqual([*(solids.HOUSE / "in").iterdir(), *(solids.HOUSE / "out").iterdir()], [])
        self.assertEqual(self.maker.freed, 1, "the card is given back")
        self.assertEqual(solids.order("aaaaaaaaaaaa.jpg"), key)
        self.assertEqual(len(self.maker.graphs), 2, "what is made once is not made again")

    def test_a_cut_out_is_not_cut_a_second_time(self) -> None:
        key = solids.order(self.photo("cut-bbbbbbbbbbbb.webp", square_cut_out(), "WEBP"))
        self.made(key)
        self.assertEqual([any(n["class_type"] == "SaveGLB" for n in g.values()) for g in self.maker.graphs], [True])
        self.assertTrue((common.MATERIALS / key).is_file())

    def test_the_thing_is_cut_free_with_the_scissors_that_keep_a_printed_package_whole(self) -> None:
        self.made(solids.order(self.photo("ffffffffffff.jpg")))
        used = [n["inputs"]["bg_removal_name"] for g in self.maker.graphs for n in g.values() if n["class_type"] == "LoadBackgroundRemovalModel"]
        self.assertEqual(used, [painter.CUTTER])

    def test_the_soft_edges_of_a_picture_that_was_cut_out_before_stay_as_he_sees_them(self) -> None:
        picture = square_cut_out()
        picture.paste((200, 30, 30, 128), (50, 50, 54, 150))
        key = solids.order(self.photo("cut-real-bbbbbbbbbbbb.webp", picture, "PNG"))
        self.made(key)
        with Image.open(common.MATERIALS / key.replace(".glb", ".png")) as poster:
            self.assertEqual(poster.getpixel((1, 50)), (200, 30, 30, 128))

    def test_a_real_person_is_never_made_nor_anyone_who_cannot_be_looked_at(self) -> None:
        self.photo("cccccccccccc.jpg")
        self.ask.return_value = {"person": True}
        with self.assertRaises(solids.Person):
            solids.order("cccccccccccc.jpg")
        for self.ask.side_effect, self.ask.return_value in ((None, {}), (TimeoutError("no model"), None)):
            self.assertIsNone(solids.order("cccccccccccc.jpg"))
        self.assertEqual(self.maker.graphs, [])

    def test_without_the_service_or_the_picture_nothing_is_promised(self) -> None:
        self.assertIsNone(solids.order("gone.jpg"))
        self.maker.down = True
        self.assertIsNone(solids.order(self.photo("dddddddddddd.jpg")))

    def test_a_picture_with_nothing_to_cut_out_stays_flat_and_is_tried_again(self) -> None:
        self.maker.cut = Image.new("RGBA", (200, 200), (0, 0, 0, 0))
        key = solids.order(self.photo("eeeeeeeeeeee.jpg"))
        with self.assertRaises(ValueError):
            solids.job(common.MATERIALS / key).result(20)
        self.assertFalse((common.MATERIALS / key).is_file())
        self.maker.cut = square_cut_out()
        self.made(solids.order("eeeeeeeeeeee.jpg"))
        self.assertTrue((common.MATERIALS / key).is_file())


class AskedTest(StageTest):
    """What is made into 3D when he asks for it."""

    PHOTO = {"key": "111111111111.jpg", "kind": "photo", "of": "에어 조던 1", "source": "nike.com"}

    def setUp(self) -> None:
        super().setUp()
        self.plan: dict = {}
        self.ordered: list[str] = []
        self.refuse = False
        self.library: list[dict] = []
        self.found = [{"key": "222222222222.jpg", "kind": "photo", "of": "에어 조던 1", "source": "위키백과"}]

        def order(source: str) -> str | None:
            self.ordered.append(source)
            return None if self.refuse else "3d-made.glb"
        for patch in (mock.patch.object(lookup.models, "stream_model", lambda model, system, user, on_text, stop, most: on_text(json.dumps(self.plan))),
                      mock.patch.object(solids, "order", order), mock.patch.object(lookup, "photos", lambda ko, en: self.found),
                      mock.patch.object(lookup, "solid", lambda ko, en: self.library), mock.patch.object(lookup, "web", lambda *a: None)):
            patch.start()
            self.addCleanup(patch.stop)
        self.see = {"follows": True, "see": {"ko": "에어 조던 1", "en": "Air Jordan 1"}}

    def look(self, ask: str, have: dict | None = None) -> dict:
        return lookup.look_up(ask, "some/model", have)

    def keys(self, data: dict) -> set[str]:
        return {m["key"] for m in data.get("materials", [])}

    def test_the_picture_of_the_thing_on_the_screen_is_the_one_made(self) -> None:
        self.plan, self.library = self.see, [{"key": "3d-other.glb", "kind": "solid", "of": "에어 조던 1"}]
        data = self.look("이거 3D로 변환해서 보여줘", {"materials": [self.PHOTO]})
        self.assertEqual(self.ordered, [self.PHOTO["key"]], "what he sees, not another one from a library")
        solid = next(m for m in data["materials"] if m["kind"] == "solid")
        self.assertEqual((solid["key"], solid["of"]), ("3d-made.glb", "에어 조던 1"))
        self.assertIn("nike.com", solid["source"])
        self.assertIn("AI", solid["source"], "it says that the unseen sides are made up")

    def test_with_nothing_on_the_screen_a_true_model_comes_first_and_else_the_photograph_found_is_made(self) -> None:
        self.plan, self.library = self.see, [{"key": "3d-true.glb", "kind": "solid", "of": "에어 조던 1"}]
        self.assertIn("3d-true.glb", self.keys(self.look("에어 조던 1을 3D로 보여줘")))
        self.assertEqual(self.ordered, [])
        self.library = []
        data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertEqual(self.ordered, ["222222222222.jpg"])
        self.assertEqual(self.keys(data), {"222222222222.jpg", "3d-made.glb"})
        self.assertNotIn("not_found", data)

    def test_what_he_points_at_is_made_even_when_nobody_can_name_it(self) -> None:
        self.plan = {"follows": True, "nothing": True}
        data = self.look("화면에 있는 거 3D 변환해 줘", {"on_screen": ["cut-333333333333.webp", "111111111111.jpg"], "materials": [self.PHOTO]})
        self.assertEqual(self.ordered, ["cut-333333333333.webp"])
        self.assertIn("3d-made.glb", self.keys(data))
        self.assertNotIn("on_screen", data)

    def test_another_photo_of_the_thing_is_made_anew_and_what_stands_in_3d_stays(self) -> None:
        self.plan = self.see
        made = {"key": "3d-0123456789ab.glb", "kind": "solid", "of": "에어 조던 1", "source": "AI"}
        other = {**self.PHOTO, "key": "999999999999.jpg"}
        data = self.look("이거 3D로 보여줘", {"materials": [made, other], "on_screen": [other["key"]]})
        self.assertEqual(self.ordered, [other["key"]])
        self.assertEqual({m["key"] for m in data["materials"] if m["kind"] == "solid"}, {"3d-made.glb"})
        self.ordered.clear()
        data = self.look("이거 3D로 보여줘", {"materials": [made, other], "on_screen": [made["key"], other["key"]]})
        self.assertEqual(self.ordered, [])
        self.assertIn(made["key"], self.keys(data))

    def test_the_thing_in_3d_of_before_is_not_shown_for_another_one_that_is_named(self) -> None:
        made = {"key": "3d-0123456789ab.glb", "kind": "solid", "of": "바나나맛우유", "source": "AI"}
        self.plan, self.found = self.see, []
        data = self.look("에어 조던 1을 3D로 보여줘", {"materials": [made], "on_screen": [made["key"]]})
        self.assertNotIn(made["key"], self.keys(data))
        self.assertIn("에어 조던 1 3D 모델", data["not_found"])

    def test_a_slow_search_of_the_libraries_does_not_hold_up_the_photograph(self) -> None:
        self.plan, late = self.see, threading.Event()
        self.addCleanup(late.set)
        with mock.patch.object(lookup, "solid", lambda ko, en: late.wait(30) and []), mock.patch.object(lookup, "LIBRARY_S", 0.05):
            data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertIn("3d-made.glb", self.keys(data))

    def test_a_photo_that_is_found_late_is_still_made_and_not_told_as_missing(self) -> None:
        """2026-12-27: finding, cutting out and looking for people took 9.5 s and the look-up closed after 9.2. The screen said that there
        was no 3D model, while the thing was made and thrown away."""
        self.plan = self.see

        def late(ko: str, en: str) -> list[dict]:
            time.sleep(0.6)
            return self.found
        with mock.patch.multiple(lookup, DEADLINE=0.1, LEAST=0.1, PHOTO_PATIENCE=0.2, photos=late):
            data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertIn("3d-made.glb", self.keys(data))
        self.assertNotIn("not_found", data)

    def test_the_photo_is_waited_for_when_the_3d_made_from_it_is_there_first(self) -> None:
        """1.2.39: both are handed in by jobs of their own. When the 3D model came first, the photo it was made from was told as missing."""
        self.plan, submit, made = self.see, lookup.JOBS.submit, threading.Event()

        def in_this_order(run, label: str = "", *work):
            def after():
                made.wait(10)
                time.sleep(0.5)  # longer than a photo has
                return work[0]()
            job = submit(run, label, after) if label.endswith("사진") else submit(run, *([label, *work] if work else []))
            if label.endswith("3D 모델"):
                job.add_done_callback(lambda _: made.set())
            return job
        with mock.patch.multiple(lookup, DEADLINE=0.1, LEAST=0.1, PHOTO_PATIENCE=0.2), mock.patch.object(lookup, "JOBS", mock.Mock(submit=in_this_order)):
            data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertEqual(self.keys(data), {"222222222222.jpg", "3d-made.glb"})
        self.assertNotIn("not_found", data)

    def test_what_he_points_at_is_waited_for_as_long(self) -> None:
        self.plan = {"follows": True, "nothing": True}

        def order(source: str) -> str:
            time.sleep(0.5)
            return "3d-made.glb"
        with mock.patch.multiple(lookup, DEADLINE=0.1, LEAST=0.1), mock.patch.object(solids, "order", order):
            data = self.look("이거 3D로 보여줘", {"materials": [self.PHOTO], "on_screen": [self.PHOTO["key"]]})
        self.assertIn("3d-made.glb", self.keys(data))

    def test_only_the_thing_is_waited_for_and_no_slow_page(self) -> None:
        self.plan, late = {**self.see, "web": ["에어 조던 1 출시 가격"]}, threading.Event()
        self.addCleanup(late.set)
        began = time.monotonic()
        with mock.patch.multiple(lookup, DEADLINE=0.3, LEAST=0.1, PHOTO_PATIENCE=0.3, web=lambda *a: late.wait(30)):
            data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertLess(time.monotonic() - began, 3)
        self.assertIn("3d-made.glb", self.keys(data))
        self.assertEqual(data["not_found"], ["에어 조던 1 출시 가격"])

    def test_a_product_is_made_from_the_true_photo_without_its_background(self) -> None:
        cut = {"key": "cut-real-0123456789ab.webp", "kind": "photo", "of": "에어 조던 1", "source": "nike.com"}
        self.plan = {**self.see, "goods": True}
        with mock.patch.object(lookup, "product_photos", lambda ko, en: [cut]):
            data = self.look("에어 조던 1을 3D로 보여줘")
        self.assertEqual(self.ordered, [cut["key"]])
        self.assertEqual(self.keys(data), {cut["key"], "3d-made.glb"})

    def test_the_name_of_the_thing_may_be_spaced_otherwise_than_the_one_on_its_photo(self) -> None:
        self.plan = {"follows": True, "see": {"ko": "에어조던1", "en": "Air Jordan 1"}}
        self.look("에어 조던 1을 3D로 보여줘", {"materials": [self.PHOTO], "on_screen": [self.PHOTO["key"]]})
        self.assertEqual(self.ordered, [self.PHOTO["key"]])

    def test_why_a_real_person_is_not_made_is_said(self) -> None:
        def order(source: str) -> None:
            raise solids.Person(source)
        self.plan = self.see
        with mock.patch.object(solids, "order", order):
            data = self.look("이거 3D로 보여줘", {"materials": [self.PHOTO]})
        self.assertEqual(data["cannot"], "실제 사람의 사진은 3D로 만들지 않는다")
        self.assertNotIn("cannot", self.look("이거 얼마야?", data), "it is not said again with the next question")

    def test_what_is_made_is_not_told_as_missing_because_no_page_has_it(self) -> None:
        self.plan = {**self.see, "web": ["에어 조던 1"]}

        def web(query, plan, ask, model, report) -> None:
            report("not_found", "에어 조던 1 3D 변환")
            report("not_found", "출시 가격")
        with mock.patch.object(lookup, "web", web):
            self.assertEqual(self.look("이거 3D로 보여줘", {"materials": [self.PHOTO]})["not_found"], ["출시 가격"])

    def test_a_plan_that_forgets_what_is_to_be_seen_does_not_forget_the_3d(self) -> None:
        self.plan = {"follows": True, "wiki": {"ko": "에어 조던 1", "en": "Air Jordan 1"}}
        self.assertIn("3d-made.glb", self.keys(self.look("에어 조던 1을 3D로 보여줘")))
        self.plan = {"follows": True, "web": ["에어 조던 1 가격"]}
        self.assertIn("3D 모델", self.look("에어 조던 1을 3D로 보여줘")["not_found"], "nobody has named the thing, and he hears so")

    def test_a_wish_for_3d_that_he_takes_back_makes_nothing(self) -> None:
        shown = {"materials": [self.PHOTO], "on_screen": [self.PHOTO["key"]]}
        for ask in ("이거 3D로 하지 마", "이거 3D로 보여주지 마", "3D로 보여주지 말고 사진으로 보여 줘", "3D 모델 말고 사진으로 보여 줘", "이거 3D로 보여줘, 하지 마",
                    "이거 3D로 보여줘 말고 사진으로 보여 줘", "이거 3D로 보여 줘 아니야 됐어", "이거 3D로 보여 줘. 취소",
                    "이거 3D로 보여줘, 다음에 하자", "이거 3D로 보여줘 나중에"):
            for self.plan in (self.see, {"follows": True, "nothing": True}):
                self.look(ask, shown)
                self.assertEqual(self.ordered, [], ask)
        for ask in ("이거 말고 에어 조던 1을 3D로 보여 줘", "이거 3D로 보여 줘, 글자는 넣지 마", "이거 3D로 보여 줘 설명은 하지 말고", "이거 3D로 보여 주고 글자는 넣지 마"):
            self.plan = self.see
            self.look(ask, shown)
            self.assertEqual(self.ordered, [self.PHOTO["key"]], ask)
            self.ordered.clear()

    def test_the_picture_he_points_at_goes_before_an_older_3d_of_the_same_name(self) -> None:
        old = {"key": "3d-0123456789ab.glb", "kind": "solid", "of": "에어 조던 1", "source": "AI"}
        other = {**self.PHOTO, "key": "999999999999.jpg", "of": "조던 신발"}
        self.plan = self.see
        for ask in ("이거 3D로 보여줘", "이걸 3D로 보여줘", "그걸 3D로 보여줘"):
            data = self.look(ask, {"materials": [old, other], "on_screen": [other["key"]]})
            self.assertEqual((self.ordered, "3d-made.glb" in self.keys(data)), ([other["key"]], True), ask)
            self.ordered.clear()
        self.look("에어 조던 1을 3D로 보여줘", {"materials": [old, other], "on_screen": [other["key"]]})
        self.assertEqual(self.ordered, [], "named, it is there already")

    def test_nothing_is_made_unless_3d_is_asked_for_and_a_refusal_is_said(self) -> None:
        self.plan = self.see
        self.look("이거 얼마야?", {"materials": [self.PHOTO], "on_screen": [self.PHOTO["key"]]})
        self.assertEqual(self.ordered, [])
        self.refuse = True
        self.assertEqual(self.look("이거 3D로 보여줘", {"materials": [self.PHOTO]})["not_found"], ["에어 조던 1 3D 모델"])


class OnScreenTest(SessionCase):
    def test_the_look_up_hears_which_pictures_stand_on_the_screen_the_thing_first(self) -> None:
        heard: list[dict] = []

        async def look(ask, model, have, *rest):
            heard.append(have)
            yield {"now": "x"}

        async def day() -> None:
            s = self.session(Page())
            s.resting = False
            for cid, key in (("thing", "cut-real-333333333333.webp"), ("aside", "111111111111.jpg"), ("main", "cut-555555555555.webp"), ("back", "pic-444444444444.webp")):
                await s.send({"type": "cue", "stream": "q1", "xml": f'<cue id="{cid}" layer="art"><figure data-material="{key}"></figure></cue>'})
            with mock.patch.object(lookup, "look_up_stream", look):
                await asyncio.create_task(s.ask({"ask": "이거 3D로 보여줘", "look_up": True}))  # a task of its own: the next question ends it
                await asyncio.create_task(s.ask({"ask": "그거 뭐야", "look_up": True}))
        asyncio.run(day())
        self.assertEqual(heard[0]["on_screen"], ["cut-real-333333333333.webp", "cut-555555555555.webp", "111111111111.jpg"])
        self.assertNotIn("on_screen", heard[1])


if __name__ == "__main__":
    unittest.main()
