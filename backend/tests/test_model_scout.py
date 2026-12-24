import sys
import unittest
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_scout

NOW = datetime(2026, 12, 25, tzinfo=timezone.utc)
LEFT = {"disk": 300e9, "card": 20e9}


def model(id="a/b", files=(("model.safetensors", 2e9), ("config.json", 1000)), licence="apache-2.0", **more):
    return {"id": id, "sha": "c0ffee", "cardData": {"license": licence}, "lastModified": "2026-11-01T00:00:00.000Z", "downloads": 1000, "likes": 50,
            "siblings": [{"rfilename": name, "size": size} for name, size in files], **more}


class ScoutTest(unittest.TestCase):
    def against(self, **more):
        return " ".join(model_scout.judged(model(**more), LEFT, NOW)["against"])

    def test_what_speaks_against_a_model(self):
        self.assertEqual(self.against(), "")
        self.assertIn("no weights that can be opened safely", self.against(files=[("pytorch_model.bin", 2e9)]))
        self.assertIn("gated", self.against(gated="manual"))
        self.assertIn("read it first", self.against(licence="cc-by-nc-4.0"))
        self.assertIn("licence unknown", self.against(licence=None))
        self.assertIn("code of its own", self.against(files=[("model.safetensors", 1e9), ("modeling_x.py", 10)]))
        self.assertIn("do not fit on a card", self.against(files=[("model.safetensors", 18e9)]))

    def test_a_recent_one_goes_before_an_old_one_that_is_as_popular(self):
        new, old = (model_scout.judged(model(lastModified=f"{year}-11-01T00:00:00.000Z"), LEFT, NOW)["worth"] for year in (2026, 2022))
        self.assertGreater(new, old)

    def test_every_word_is_tried_and_a_model_is_named_once(self):
        asked = []

        def get(path, **more):
            if path == "/api/models":
                asked.append(more)
                return [{"id": "a/b"}, {"id": "c/broken"}]
            if "broken" in path:
                raise OSError("404")
            return model()

        found = model_scout.find("korean singing voice", "text-to-audio", get=get, left=LEFT, now=NOW)
        self.assertEqual([one["id"] for one in found], ["a/b"])
        self.assertEqual({one.get("search") for one in asked}, {"korean singing voice", "korean", "singing", "voice", None})

    def test_what_must_not_come_does_not_come(self):
        for bad in (model(files=[("model.pt", 1e9)]), model(gated="auto"), model(files=[("model.safetensors", 80e9)])):
            with self.assertRaises(ValueError):
                model_scout.bring("a/b", get=lambda path, **more: bad, left=LEFT)


if __name__ == "__main__":
    unittest.main()
