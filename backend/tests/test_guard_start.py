"""What has to run for as long as the gateway lives is started when it comes up: a loop that nobody starts does nothing, and nobody hears of it."""
import ast
import inspect
import textwrap
import unittest
from types import SimpleNamespace
from unittest import mock

import actions
import agent_jobs
import company_calendar
import dev_loop
import rex_observer
import stage_link
import support_store


def loops() -> list[str]:
    """The coroutines of ``Actions`` that need nothing to be given and go round for ever: nobody calls them with what they are to do, so somebody has to start them."""
    found = []
    for node in ast.parse(textwrap.dedent(inspect.getsource(actions.Actions))).body[0].body:
        if isinstance(node, ast.AsyncFunctionDef) and len(node.args.args) - len(node.args.defaults) <= 1 and any(isinstance(n, ast.While) for n in ast.walk(node)):
            found.append(node.name)
    return found


def on_demand() -> set[str]:
    """The coroutines that a method of ``Actions`` itself spawns: they run while there is something to do, like the watch over the changes of the app."""
    found = set()
    for node in ast.walk(ast.parse(textwrap.dedent(inspect.getsource(actions.Actions)))):
        if isinstance(node, ast.Call) and ast.unparse(node.func) == "self.spawn" and node.args and isinstance(node.args[0], ast.Call) and isinstance(node.args[0].func, ast.Attribute):
            found.add(node.args[0].func.attr)
    return found


class StartTest(unittest.TestCase):
    def test_every_loop_of_the_actions_is_started_by_somebody(self) -> None:
        """1.2.1: 1.2.0 found the mistakes of hers that come again and again, and nothing ever started the loop that asks him about them."""
        started: list[str] = []

        def spawn(self, work):
            started.append(work.__qualname__)
            work.close()

        deps = SimpleNamespace(memory=None)
        with mock.patch.object(rex_observer, "RexObserver"), mock.patch.object(dev_loop, "DevLoop"), mock.patch.object(stage_link, "StageLink"), \
                mock.patch.object(company_calendar, "Diary"), mock.patch.object(support_store, "Store"), mock.patch.object(agent_jobs, "load", lambda: []), \
                mock.patch.object(actions, "load_state", lambda: {}), mock.patch.object(actions.Actions, "spawn", spawn):
            actions.install(deps)
            deps.on_start()
        self.assertTrue(loops(), "the loops of the actions are no more to be found")
        for name in loops():
            self.assertTrue(f"Actions.{name}" in started or name in on_demand(), f"nobody starts {name}")


if __name__ == "__main__":
    unittest.main()
