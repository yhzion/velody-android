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
    def setUp(self):
        self.enterContext(mock.patch.object(model_choice, "_refused_efforts", set()))
        self.enterContext(mock.patch.object(model_choice, "current", return_value=model_choice.DEFAULTS.copy()))

    def test_a_summary_is_asked_without_thinking(self):
        sent = []

        def send(url, payload, headers, timeout):
            sent.append((payload["model"], payload.get("reasoning_effort")))
            return {"choices": [{"message": {"content": "{}"}}]}

        with mock.patch.object(model_choice, "post", send), mock.patch.object(model_choice, "_rests", {}):
            model_choice.answer("notes", [{"role": "user", "content": "x"}], 2400, 5)
        self.assertEqual(sent, [(model_choice.DMVM_FLASH, "none")])

    def test_flash_stand_ins_skip_thinking_only_for_quick_answers(self):
        sent = {}

        def send(url, payload, headers, timeout):
            if payload["model"] != model_choice.DMVM_FLASH:
                return {"choices": [{"message": {"content": ""}}]}
            sent[name] = payload.get("reasoning_effort")
            return {"choices": [{"message": {"content": "ok"}}]}

        with mock.patch.object(roles, "_resting", {}):
            for name in roles.load_roles():
                roles.call_role(name, [{"role": "user", "content": "x"}], transport=send)
        self.assertEqual(sent, {"mind": "none", "quick": "none", "creative": "none", "lesson": "none", "speech": "none", "deep": "high", "hard": "xhigh"})
