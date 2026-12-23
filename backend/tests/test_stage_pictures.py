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
        path, body = sent.call_args.args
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


if __name__ == "__main__":
    unittest.main()
