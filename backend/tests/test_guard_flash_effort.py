"""At "low" dmvm-flash spends the answer's budget on thinking: 9 of 60 made-up summaries came back cut off or empty (2027-01-01).
Where it is to answer quickly it is asked without thinking."""

import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_choice
import roles


class NotThinkingTest(unittest.TestCase):
    def test_a_summary_is_asked_without_thinking(self):
        sent = []

        def send(url, payload, headers, timeout):
            sent.append((payload["model"], payload.get("reasoning_effort")))
            return {"choices": [{"message": {"content": "{}"}}]}

        with mock.patch.object(model_choice, "PATH", Path("/nonexistent/models.json")), mock.patch.object(model_choice, "post", send), mock.patch.object(model_choice, "_rests", {}):
            model_choice.answer("notes", [{"role": "user", "content": "x"}], 2400, 5)
        self.assertEqual(sent, [(model_choice.DMVM_FLASH, "none")])

    def test_no_pool_asks_the_flash_model_for_a_little_thought(self):
        pools = roles.load_roles()
        self.assertTrue(pools)
        for name, entries in pools.items():
            for entry in entries:
                if entry["model"] == model_choice.DMVM_FLASH:
                    self.assertNotEqual(entry.get("reasoning_effort"), "low", name)
