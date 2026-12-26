import subprocess
import sys
import unittest
from unittest import mock

from test_stage_sandbox import StageTest, common, cues, painter


def ordered(figure: str) -> str:
    return painter.order_pictures(f'<cue id="a" layer="art">{figure}</cue>')


class OrderPicturesTest(StageTest):
    def key(self, figure: str) -> str:
        cue = ordered(figure)
        self.assertNotIn("data-picture", cue)
        key = cue.split('data-material="')[1].split('"')[0]
        self.assertRegex(key, r"^[\w-]+\.\w+$")
        job = painter.job(common.MATERIALS / key)
        if job:
            job.exception(10)  # the painter is not there; the order must be over before the network comes back
        return key

    def test_an_order_reaches_the_painter_with_its_models(self) -> None:
        """The other tests have no painter, and there any mistake looks like his absence."""
        with mock.patch.object(painter, "painter", return_value={"prompt_id": "7"}) as sent:
            self.assertEqual(painter.order({"out": painter.node("SaveImage")}, front=True), "7")
        path, body, _ = sent.call_args.args
        self.assertEqual(path, "/prompt")
        self.assertTrue(body["front"])
        self.assertEqual(set(body["prompt"]), {*painter.MODELS, "out"})

    def test_a_description_becomes_a_file_the_stage_can_wait_for(self) -> None:
        cue = ordered('<figure class="big" data-picture="a red fox in snow"></figure>')
        key = cue.split('data-material="')[1].split('"')[0]
        job = painter.job(common.MATERIALS / key)
        self.assertIsNotNone(job)
        self.assertIsNotNone(job.exception(10))  # tried, and the missing painter is reported instead of hidden
        self.assertIn('class="big"', cue)
        self.assertTrue(cue.startswith('<cue id="a" layer="art"><figure') and cue.endswith("</figure></cue>"), cue)

    def test_the_same_picture_has_the_same_name_and_another_one_another(self) -> None:
        fox = self.key('<figure data-picture="a fox"></figure>')
        self.assertEqual(fox, self.key('<figure id="again" data-picture="a fox"></figure>'))
        self.assertNotEqual(fox, self.key('<figure data-picture="a wolf"></figure>'))
        self.assertNotEqual(fox, self.key('<figure data-picture="a fox" data-shape="wide"></figure>'))

    def test_a_picture_that_exists_is_not_painted_again(self) -> None:
        key = self.key('<figure data-picture="a heron"></figure>')
        (common.MATERIALS / key).write_bytes(b"painted")
        painter.painting.pop(key, None)
        self.internet.reset_mock()
        self.assertEqual(self.key('<figure data-picture="a heron"></figure>'), key)
        self.assertIsNone(painter.job(common.MATERIALS / key))
        self.internet.assert_not_called()

    def test_several_pictures_and_everything_else(self) -> None:
        cue = ordered('<figure data-picture="a moon"></figure><p>달과 <b>별</b></p><figure data-material="yt-abc"></figure>'
                      '<figure data-picture="a star"></figure>')
        self.assertEqual(cue.count("data-material="), 3)
        self.assertIn('<p>달과 <b>별</b></p><figure data-material="yt-abc"></figure>', cue)

    def test_motion_text_is_dropped_and_nothing_is_filmed(self) -> None:
        cue = ordered('<figure data-picture="a calm sea" data-motion="waves roll in"></figure>'
                      '<figure data-material="yt-abc" data-motion="waves roll in"></figure>')
        self.assertNotIn("data-motion", cue)
        self.assertEqual(cue.count("data-"), cue.count("data-material="))  # material keys only, nothing else
        self.assertNotIn("waves roll in", cue)
        self.assertIn('<figure data-material="yt-abc"></figure>', cue)
        self.assertTrue(all(not k.endswith(".webm") for k in painter.painting))

    def test_beside_what_was_looked_up_nothing_is_painted_but_a_photo_may_be_changed(self) -> None:
        cue = '<cue id="a"><figure class="big" data-picture="a fox" data-world="ink" data-cut data-as="vector" data-parts="fox"></figure><figure data-material="fox.jpg" {}></figure></cue>'
        with mock.patch.object(painter, "picture") as painted, mock.patch.object(painter, "edit", return_value="pic-1.webp") as edited:
            self.assertEqual(painter.order_pictures(cue.format('data-edit="at night"'), paint=False),
                             '<cue id="a"><figure class="big"></figure><figure data-material="pic-1.webp"></figure></cue>')
            drawn = 'data-as="vector" data-parts="fox"'
            self.assertIn(f'<figure data-material="fox.jpg" {drawn}>', painter.order_pictures(cue.format(drawn), paint=False))
        painted.assert_not_called()
        edited.assert_called_once_with("fox.jpg", "at night")

    def test_cleaning_a_cue_orders_its_pictures(self) -> None:
        with mock.patch.object(painter, "order_pictures", return_value="ordered") as order:
            self.assertEqual(cues.clean('<cue id="a"><figure data-picture="a fox"></figure></cue>'), "ordered")
        order.assert_called_once()

    def test_cut_pictures_are_painted_smaller_than_full_ones(self) -> None:
        graphs: list[dict] = []

        def captured(graph: dict, front: bool) -> str:
            graphs.append(graph)
            raise RuntimeError("no painter")

        keys = {}
        with mock.patch.object(painter, "order", side_effect=captured):
            for shape in painter.SHAPES:
                for cut in (False, True):
                    key = painter.picture("a small paper boat for sizes", shape, cut=cut)
                    keys[shape, cut] = key
                    self.addCleanup(painter.painting.pop, key, None)
                    self.assertIsInstance(painter.painting[key].exception(10), RuntimeError)
        sizes = [(g["canvas"]["inputs"]["width"], g["canvas"]["inputs"]["height"]) for g in graphs]
        expected = [size for shape in painter.SHAPES for size in (painter.SHAPES[shape], painter.CUT_SHAPES[shape])]
        self.assertEqual(sizes, expected)
        for shape in painter.SHAPES:
            self.assertNotEqual(keys[shape, False], keys[shape, True])
            self.assertLess(painter.CUT_SHAPES[shape][0] * painter.CUT_SHAPES[shape][1],
                            painter.SHAPES[shape][0] * painter.SHAPES[shape][1])


class DepthTest(StageTest):
    """A map lies beside a painted picture as soon as a page asks for it."""
    WORKER = """import json, sys
for line in sys.stdin:
    picture, target = json.loads(line)
    if open(picture).read() == "spoiled":
        print("cannot read it", flush=True)
    else:
        open(target, "w").write("map of " + picture.rsplit("/", 1)[1])
        print(flush=True)
"""

    def setUp(self) -> None:
        popen = subprocess.Popen
        super().setUp()
        self.program.side_effect = popen
        for name, value in (("SURVEYOR", [sys.executable, "-c", self.WORKER]), ("surveying", None)):
            patch = mock.patch.object(painter, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.addCleanup(self.leave)

    def leave(self) -> None:
        if painter.surveying:
            painter.surveying.communicate()

    def picture(self, name: str, content: str = "painted"):
        f = common.MATERIALS / f"{name}.webp"
        f.write_text(content)
        self.addCleanup(f.unlink)
        depth = common.MATERIALS / f"{name}.depth.webp"
        self.addCleanup(depth.unlink, missing_ok=True)
        self.addCleanup(painter.painting.pop, depth.name, None)
        return depth

    def test_a_map_is_made_when_it_is_asked_for_and_only_once(self) -> None:
        depth = self.picture("pic-aaaa")
        painter.job(depth).result(10)
        self.assertEqual("map of pic-aaaa.webp", depth.read_text())
        depth.write_text("kept")
        painter.job(depth).result(10)
        self.assertEqual("kept", depth.read_text())

    def test_one_process_makes_them_all_and_a_dead_one_is_replaced(self) -> None:
        first, second, third = (self.picture(f"pic-bbb{n}") for n in range(3))
        painter.job(first).result(10)
        painter.job(second).result(10)
        self.assertEqual(1, self.program.call_count)
        painter.surveying.communicate()
        painter.job(third).result(10)
        self.assertTrue(third.is_file())

    def test_a_picture_that_cannot_be_read_does_not_spoil_the_next(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "cannot read it"):
            painter.job(self.picture("pic-cccc", "spoiled")).result(10)
        good = self.picture("pic-dddd")
        painter.job(good).result(10)
        self.assertTrue(good.is_file())

    def test_it_waits_for_a_picture_that_is_still_being_painted(self) -> None:
        depth = self.picture("pic-eeee", "spoiled")
        source = common.MATERIALS / "pic-eeee.webp"
        painter.painting[source.name] = painter.painters.submit(lambda: source.write_text("painted") and None)
        self.addCleanup(painter.painting.pop, source.name, None)
        painter.job(depth).result(10)
        self.assertTrue(depth.is_file())

    def test_nothing_is_begun_for_a_picture_that_does_not_exist(self) -> None:
        self.assertIsNone(painter.job(common.MATERIALS / "pic-ffff.depth.webp"))
        self.program.assert_not_called()


if __name__ == "__main__":
    unittest.main()
