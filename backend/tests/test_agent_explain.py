import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import agent_explain
from agent_reach import Refused


class ExplanationTest(unittest.TestCase):
    def test_reformatted_source_is_not_an_explanation(self):
        for name, source, answer in (
            ("command", "git  status --short", "git status --short를 실행해요."),
            ("example.js", "// example\nconst total = a + b;", "두 수를 더해요. const total=a+b;"),
            ("example.py", "print(total)", "print( total )을 실행해요."),
            ("command", "git status", "git\nstatus를 실행해요."),
        ):
            with self.subTest(name=name, answer=answer), patch.object(agent_explain.model_choice, "answer", return_value=answer):
                with self.assertRaisesRegex(Refused, "설명"):
                    agent_explain.explain("컴퓨터", [(name, source)])

    def test_explanation_can_name_the_file(self):
        answer = "report.txt에 두 수의 합을 저장해요."
        with patch.object(agent_explain.model_choice, "answer", return_value=answer):
            self.assertEqual(agent_explain.explain("컴퓨터", [("sum.py", 'save("report.txt", a + b)')]), answer)
