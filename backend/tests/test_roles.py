import contextlib
import io
import json
import sys
import tempfile
import time
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_choice
import roles


def setUpModule():
    """The model the boss has chosen on this machine must not decide these tests."""
    home = tempfile.TemporaryDirectory()
    unittest.addModuleCleanup(home.cleanup)
    choice = mock.patch.object(model_choice, "PATH", Path(home.name) / "models.json")
    choice.start()
    unittest.addModuleCleanup(choice.stop)


def ok(content):
    return {"choices": [{"message": {"content": content}}]}


def http_error(url, code, message):
    error = urllib.error.HTTPError(url, code, message, {}, io.BytesIO(b""))
    error.close()
    return error


class ModelRolesFileTest(unittest.TestCase):
    def test_model_roles_file_defines_all_pools_in_order(self):
        data = roles.load_roles()
        self.assertEqual(
            set(data),
            {"mind", "quick", "deep", "hard", "creative", "lesson", "speech"},
        )
        self.assertEqual(data["mind"][0]["model"], "datamaker/bunker-flash")
        self.assertEqual(
            [e["model"] for e in data["quick"]],
            ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"],
        )
        self.assertEqual(
            [e["model"] for e in data["deep"]],
            ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"],
        )
        self.assertEqual(
            [e["model"] for e in data["hard"]],
            ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"],
        )
        self.assertEqual(data["quick"][1]["reasoning_effort"], "low")
        self.assertEqual(data["hard"][1]["reasoning_effort"], "max")
        self.assertEqual([e["model"] for e in data["lesson"]], ["anthropic/claude-sonnet-5-6", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"])
        self.assertEqual([e["model"] for e in data["speech"]], ["anthropic/claude-opus-5-6", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"])

    def test_whoever_he_chooses_for_lessons_takes_its_time(self):
        model_choice.PATH.write_text(json.dumps({"lesson": roles.EAGER}), encoding="utf-8")
        self.addCleanup(model_choice.PATH.unlink)
        self.assertEqual([(e["model"], e["timeout"]) for e in roles.load_roles()["lesson"]], [(roles.EAGER, 150), (model_choice.GLM, 150), (model_choice.DMVM_FLASH, 150), (model_choice.DMVM_NANO, 150)])


class CallRoleTest(unittest.TestCase):
    def setUp(self):
        resting = mock.patch.object(roles, "_resting", {})
        resting.start()
        self.addCleanup(resting.stop)

    def test_a_silent_model_costs_him_its_patience_only_once(self):
        asked = []

        def transport(url, payload, headers, timeout):
            asked.append(payload["model"])
            if payload["model"] == roles.model_choice.DEFAULTS["mind"]:
                raise TimeoutError("timed out")
            return ok("네")

        for role in ("mind", "quick"):  # what one spoken question takes
            self.assertEqual(roles.call_role(role, [{"role": "user", "content": "날씨"}], transport=transport).text, "네")
        self.assertEqual(asked, ["datamaker/bunker-flash", "zai/glm-5.4", "zai/glm-5.4"])

    def test_every_role_asks_the_chosen_model_first_and_another_provider_last(self):
        model_choice.PATH.write_text('{"mind": "anthropic/claude-sonnet-5-6"}', encoding="utf-8")
        self.addCleanup(model_choice.PATH.unlink)
        for role in roles.load_roles().keys() - {"lesson", "speech"}:
            asked = []

            def transport(url, payload, headers, timeout):
                asked.append(payload["model"])
                raise TimeoutError("timed out")

            with self.assertRaises(roles.RoleError):
                roles.call_role(role, [{"role": "user", "content": "x"}], transport=transport)
            self.assertEqual(asked, ["anthropic/claude-sonnet-5-6", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"], role)

    def test_a_model_that_refuses_the_effort_still_answers(self):
        efforts = []

        def transport(url, payload, headers, timeout):
            efforts.append(payload.get("reasoning_effort"))
            if "reasoning_effort" in payload:
                raise http_error(url, 400, "unknown effort")
            return ok("네")

        with mock.patch.object(model_choice, "_refused_efforts", set()):
            first = roles.call_role("quick", [{"role": "user", "content": "x"}], transport=transport)
            second = roles.call_role("quick", [{"role": "user", "content": "x"}], transport=transport)
        self.assertEqual({first.model, second.model}, {"datamaker/bunker-flash"})
        self.assertEqual(efforts, ["none", None, None])  # refused once, not asked again

    def test_quick_role_falls_back_to_second_model_on_timeout(self):
        calls = []
        input_messages = [{"role": "user", "content": "안녕"}]

        def transport(url, payload, headers, timeout):
            calls.append((url, payload, headers, timeout))
            if payload["model"] == "datamaker/bunker-flash":
                raise TimeoutError("timed out")
            return ok("  안녕하세요 보스  ")

        result = roles.call_role("quick", input_messages, max_tokens=123, transport=transport)
        self.assertIsInstance(result, roles.RoleResult)
        self.assertEqual(result.model, "zai/glm-5.4")
        self.assertEqual(result.text, "안녕하세요 보스")
        self.assertIsInstance(result.elapsed_ms, int)
        self.assertGreaterEqual(result.elapsed_ms, 0)
        self.assertEqual(
            [c[1]["model"] for c in calls],
            ["datamaker/bunker-flash", "zai/glm-5.4"],
        )
        url, payload, headers, timeout = calls[0]
        self.assertEqual(url, model_choice.CHAT_URL)
        self.assertEqual(headers["Authorization"], "Bearer opencodex-loopback")
        self.assertEqual(headers["Content-Type"], "application/json")
        self.assertEqual(payload["messages"], input_messages)
        self.assertEqual(payload["max_tokens"], 123)
        self.assertEqual(payload["reasoning_effort"], "none")
        self.assertEqual(timeout, 20)
        self.assertEqual(calls[1][3], 30)

    def test_http_error_and_empty_content_are_tried_in_order(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload["model"])
            if payload["model"] == "local/dmvm-flash":
                raise http_error(url, 503, "unavailable")
            return ok("   \n")

        with self.assertRaises(roles.RoleError) as cm:
            roles.call_role("deep", [{"role": "user", "content": "x"}], transport=transport)
        self.assertEqual(
            calls,
            ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"],
        )
        message = str(cm.exception)
        self.assertIn("local/dmvm-flash", message)
        self.assertIn("503", message)
        self.assertIn("datamaker/bunker-flash", message)
        self.assertIn("empty", message)
        self.assertEqual(len(cm.exception.attempts), 4)

    def test_all_fail_error_aggregates_every_reason(self):
        def transport(url, payload, headers, timeout):
            if payload["model"] == "datamaker/bunker-flash":
                raise http_error(url, 429, "rate limited")
            raise TimeoutError("timed out")

        with self.assertRaises(roles.RoleError) as cm:
            roles.call_role("hard", [{"role": "user", "content": "x"}], transport=transport)
        message = str(cm.exception)
        self.assertIn("datamaker/bunker-flash", message)
        self.assertIn("429", message)
        self.assertIn("local/dmvm-flash", message)
        self.assertIn("timeout", message)
        self.assertEqual(len(cm.exception.attempts), 4)
        self.assertIn(";", message)

    def test_empty_content_moves_to_next_entry(self):
        calls = []

        first, second = (e["model"] for e in roles.load_roles()["creative"][:2])

        def transport(url, payload, headers, timeout):
            calls.append(payload["model"])
            if payload["model"] == first:
                return ok("  \n ")
            return ok("두 번째 모델 응답")

        result = roles.call_role("creative", [{"role": "user", "content": "x"}], transport=transport)
        self.assertEqual(result.model, second)
        self.assertEqual(result.text, "두 번째 모델 응답")
        self.assertEqual(calls, [first, second])

    def test_malformed_response_is_treated_as_failure(self):
        first, second = (e["model"] for e in roles.load_roles()["creative"][:2])

        def transport(url, payload, headers, timeout):
            if payload["model"] == first:
                return {"choices": []}
            return ok("ok")

        result = roles.call_role("creative", [{"role": "user", "content": "x"}], transport=transport)
        self.assertEqual(result.model, second)
        self.assertEqual(result.text, "ok")

    def test_unknown_role_raises_role_error(self):
        with self.assertRaises(roles.RoleError) as cm:
            roles.call_role("does-not-exist", [{"role": "user", "content": "x"}], transport=lambda *a: ok("x"))
        self.assertIn("does-not-exist", str(cm.exception))

    def test_json_mode_adds_system_hint_and_extracts_first_json_object(self):
        calls = []
        original = [{"role": "user", "content": "분류해줘"}]

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return ok('설명입니다.\n```json\n{"kind": "weather", "args": {"when": "내일"}, "nested": {"x": 1}}\n```\n끝 {"ignored": true}')

        result = roles.call_role("mind", original, json_mode=True, transport=transport)
        parsed = json.loads(result.text)
        self.assertEqual(parsed["kind"], "weather")
        self.assertEqual(parsed["nested"], {"x": 1})
        self.assertNotIn("ignored", parsed)
        self.assertEqual(result.model, "datamaker/bunker-flash")

        sent = calls[0]["messages"]
        self.assertEqual(sent[0]["role"], "system")
        self.assertIn("json", sent[0]["content"].lower())
        self.assertEqual(sent[1], {"role": "user", "content": "분류해줘"})
        self.assertEqual(original, [{"role": "user", "content": "분류해줘"}])

    def test_json_mode_invalid_json_retries_next_model(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload["model"])
            if payload["model"] == "datamaker/bunker-flash":
                return ok("죄송합니다. JSON으로 답할 수 없습니다.")
            return ok('앞말 {"ok": true} 뒤말')

        result = roles.call_role("hard", [{"role": "user", "content": "x"}], json_mode=True, transport=transport)
        self.assertEqual(result.model, "zai/glm-5.4")
        self.assertEqual(json.loads(result.text), {"ok": True})
        self.assertEqual(calls, ["datamaker/bunker-flash", "zai/glm-5.4"])

    def test_json_mode_all_invalid_raises_with_invalid_json_reasons(self):
        def transport(url, payload, headers, timeout):
            return ok("not json at all")

        with self.assertRaises(roles.RoleError) as cm:
            roles.call_role("hard", [{"role": "user", "content": "x"}], json_mode=True, transport=transport)
        message = str(cm.exception)
        self.assertIn("datamaker/bunker-flash", message)
        self.assertIn("local/dmvm-flash", message)
        self.assertIn("invalid json", message)
        self.assertEqual(len(cm.exception.attempts), 4)

    def test_a_busy_model_with_nobody_behind_it_is_asked_until_its_time_is_over(self):
        asked, free = [], []

        def transport(url, payload, headers, timeout):
            asked.append(payload["model"])
            if len(asked) in free:
                return ok("네")
            raise http_error(url, 429, "busy")

        with mock.patch.multiple(roles, AGAIN_S=0.01, INSISTS_S=0.05):
            with self.assertRaises(roles.RoleError) as cm:
                roles.call_role("quick", [{"role": "user", "content": "x"}], transport=transport)
            self.assertEqual(asked[:3], ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash"], "whoever has somebody behind it is asked once")
            self.assertEqual(set(asked[3:]), {"local/dmvm-nano"})
            self.assertLess(len(asked), 9)
            self.assertEqual(len(cm.exception.attempts), 4)
            asked.clear(), roles._resting.clear(), free.append(5)
            self.assertEqual(roles.call_role("quick", [{"role": "user", "content": "x"}], transport=transport).model, "local/dmvm-nano")

    def test_elapsed_ms_measures_call_duration(self):
        def transport(url, payload, headers, timeout):
            time.sleep(0.02)
            return ok("ok")

        result = roles.call_role("mind", [{"role": "user", "content": "x"}], transport=transport)
        self.assertGreaterEqual(result.elapsed_ms, 15)

    def test_default_transport_posts_json_to_opencodex_endpoint(self):
        captured = {}

        class FakeResponse:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def read(self):
                return json.dumps(ok("hello")).encode("utf-8")

        def fake_urlopen(request, timeout=None):
            captured["url"] = request.full_url
            captured["headers"] = {k.lower(): v for k, v in request.header_items()}
            captured["payload"] = json.loads(request.data.decode("utf-8"))
            captured["timeout"] = timeout
            return FakeResponse()

        with mock.patch.object(roles.urllib.request, "urlopen", side_effect=fake_urlopen):
            result = roles.call_role("mind", [{"role": "user", "content": "hi"}])
        self.assertEqual(result.text, "hello")
        self.assertEqual(result.model, "datamaker/bunker-flash")
        self.assertEqual(captured["url"], model_choice.CHAT_URL)
        self.assertEqual(captured["headers"]["authorization"], "Bearer opencodex-loopback")
        self.assertEqual(captured["headers"]["content-type"], "application/json")
        self.assertEqual(captured["payload"]["model"], "datamaker/bunker-flash")
        self.assertEqual(captured["payload"]["reasoning_effort"], "none")
        self.assertEqual(captured["payload"]["messages"], [{"role": "user", "content": "hi"}])
        self.assertEqual(captured["timeout"], 8)


class StreamTest(unittest.TestCase):
    def setUp(self):
        for module, name, value in ((roles, "_resting", {}), (model_choice, "_refused_efforts", set())):
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.asked = []

    def stream(self, *behaviours, **how):
        """What the caller gets when the models, in the order they are asked, behave like this: an error or lines."""
        left = list(behaviours)

        @contextlib.contextmanager
        def connect(url, payload, headers, timeout):
            self.asked.append(payload)
            behaviour = left.pop(0)
            if isinstance(behaviour, Exception):
                raise behaviour
            yield behaviour

        out = []
        with contextlib.suppress(roles.RoleError):
            for piece in roles.stream_role("mind", [{"role": "user", "content": "안녕"}], 100, connect, **how):
                out.append(piece)
            out.append("END")
        return out

    @staticmethod
    def lines(*deltas):
        return [b": ping\n", b"\n", *(f"data: {json.dumps({'choices': [{'delta': delta}]})}\n".encode() for delta in deltas),
                b'data: {"choices": [], "usage": {}}\n', b"data: [DONE]\n"]

    def test_anthropic_mind_accepts_a_quick_turn_in_one_request(self):
        entry = {"model": model_choice.OPUS, "reasoning_effort": "none", "timeout": 1}
        with mock.patch.object(roles, "load_roles", return_value={"mind": [entry]}):
            self.assertIn("안녕", self.stream(self.lines({"content": "안녕"})))
        self.assertEqual([p["reasoning_effort"] for p in self.asked], ["minimal"])
        self.assertGreater(self.asked[0]["max_tokens"], 180)

    def test_the_answer_comes_piece_by_piece_and_thinking_as_nothing(self):
        out = self.stream(self.lines({"reasoning_content": "음"}, {"content": "안"}, {"content": "녕"}))
        self.assertEqual(out, ["", "", "안", "녕", "", "END"])
        self.assertTrue(self.asked[0]["stream"])
        self.assertEqual(self.asked[0]["reasoning_effort"], "none")

    def test_the_finished_thought_goes_only_to_the_model_that_reads_it(self):
        """Muse Glimmer answers at once after it (#94); another model chosen for the slot, and the fallback, get the messages as they are."""
        plain = [{"role": "user", "content": "안녕"}]
        stand_in = model_choice.DMVM_NANO
        for chosen, thinks in ((stand_in, False), (stand_in, True), ("datamaker/bunker-flash", False), ("anthropic/claude-sonnet-5-6", False)):
            asked = []

            @contextlib.contextmanager
            def connect(url, payload, headers, timeout):
                asked.append(payload)
                if len(asked) == 1:
                    raise TimeoutError
                yield self.lines({"content": "네"})

            roles._resting.clear()
            with mock.patch.object(model_choice, "current", lambda: {**model_choice.DEFAULTS, "mind": chosen}):
                self.assertEqual("".join(roles.stream_role("mind", plain, 100, connect, thinks=thinks)), "네")
            self.assertEqual([p["model"] for p in asked], [chosen, model_choice.GLM])
            for payload in asked:
                sent = payload["model"] == stand_in and not thinks
                self.assertEqual(payload["messages"], [*plain, model_choice.FINISHED_THOUGHT] if sent else plain)
        self.assertEqual(plain, [{"role": "user", "content": "안녕"}], "the caller's messages stay as they are")

    def test_the_eager_model_thinks_only_where_it_is_asked_to(self):
        """He waits for the first look; the second one, at what cannot be undone, may take its time."""
        seen = []
        for thinks in (False, True):
            self.assertEqual("".join(self.stream(self.lines({"content": "네"}), thinks=thinks, served=lambda model, thought: seen.append(thought))), "네END")
        self.assertEqual([(p["model"], p["reasoning_effort"]) for p in self.asked], [(roles.EAGER, "none"), (roles.EAGER, "low")])
        self.assertEqual(seen, [False, True])

    def test_a_server_that_refuses_the_finished_thought_keeps_its_effort(self):
        self.addCleanup(roles._refused_thoughts.clear)
        entry = {"model": "a", "reasoning_effort": "low", "finished_thought": "a", "timeout": 1}
        with mock.patch.object(roles, "load_roles", lambda: {"mind": [entry, {"model": "b", "timeout": 1}]}):
            with self.assertLogs("velody.roles", "WARNING"):
                self.assertEqual("".join(self.stream(http_error("u", 400, "bad"), self.lines({"content": "네"}))), "네END")
            self.assertEqual("".join(self.stream(self.lines({"content": "네"}))), "네END")
        self.assertEqual([(p["model"], p.get("reasoning_effort"), model_choice.FINISHED_THOUGHT in p["messages"]) for p in self.asked],
                         [("a", "low", True), ("a", "low", False), ("a", "low", False)], "asked again at once, and from then on without it")
        self.assertNotIn(("a", "low"), model_choice._refused_efforts)

    def test_a_server_that_refuses_the_effort_too_is_asked_a_third_time(self):
        self.addCleanup(roles._refused_thoughts.clear)
        entry = {"model": "a", "reasoning_effort": "low", "finished_thought": "a", "timeout": 1}
        with mock.patch.object(roles, "load_roles", lambda: {"mind": [entry]}):
            self.assertEqual("".join(self.stream(http_error("u", 400, "bad"), http_error("u", 400, "bad"), self.lines({"content": "네"}))), "네END")
        self.assertEqual(self.asked[-1].get("reasoning_effort"), None)
        self.assertEqual(roles._refused_thoughts, set(), "it is not known to be the reason")

    def test_a_model_that_only_keeps_the_line_open_is_given_up(self):
        given = []

        def pings():
            while len(given) < 500:
                given.append(1)
                time.sleep(0.005)
                yield b": ping\n"

        with mock.patch.object(roles, "load_roles", lambda: {"mind": [{"model": "a", "timeout": 0.05}, {"model": "b", "timeout": 1}]}):
            out = self.stream(pings(), self.lines({"content": "네"}))
        self.assertEqual("".join(out), "네END")
        self.assertLess(len(given), 100)
        self.assertEqual([p["model"] for p in self.asked], ["a", "b"])

    def test_the_next_model_is_asked_only_as_long_as_nothing_was_written(self):
        out = self.stream(TimeoutError(), self.lines({"content": "네"}))
        self.assertEqual("".join(out), "네END")
        self.assertEqual([p["model"] for p in self.asked], ["datamaker/bunker-flash", "zai/glm-5.4"])
        self.asked.clear()
        roles._resting.clear()

        def broken():
            yield from self.lines({"content": "반만"})[:3]
            raise ConnectionResetError

        self.assertEqual("".join(self.stream(broken(), self.lines({"content": "다시"}))), "반만", "no second beginning, and an error at the end")
        self.assertEqual(len(self.asked), 1)

    def test_a_busy_model_is_asked_again_when_all_behind_it_are_away(self):
        """2026-12-24: GLM, which stands in when Anthropic is away, turned one request in five away for a moment."""
        def failed(code):
            return http_error("u", code, "")

        with mock.patch.object(roles, "AGAIN_S", 0.01):
            self.assertEqual("".join(self.stream(failed(530), failed(530), failed(429), failed(429), self.lines({"content": "네"}))), "네END")
            self.assertEqual([p["model"] for p in self.asked], ["datamaker/bunker-flash", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano", "local/dmvm-nano"])
            self.asked.clear()
            self.assertEqual("".join(self.stream(failed(429), self.lines({"content": "네"}))), "네END")
            self.assertEqual([p["model"] for p in self.asked], ["local/dmvm-nano"] * 2, "the two that are away are behind it now")
            self.asked.clear()
            roles._resting.clear()
            self.assertEqual("".join(self.stream(failed(429), self.lines({"content": "네"}))), "네END")
            self.assertEqual([p["model"] for p in self.asked], ["datamaker/bunker-flash", "zai/glm-5.4"], "somebody is there: he does not wait")

    def test_a_model_that_only_thinks_or_says_nothing_is_given_up(self):
        with mock.patch.object(roles.time, "monotonic", side_effect=iter(range(0, 1000, 5)).__next__):
            out = self.stream(self.lines(*[{"reasoning_content": "음"}] * 9), self.lines({"content": "네"}))
        self.assertEqual("".join(out), "네END")
        roles._resting.clear()
        self.assertEqual("".join(self.stream(self.lines(), self.lines({"content": "네"}))), "네END")

    def test_an_answer_that_breaks_off_is_no_finished_answer(self):
        whole = self.lines({"content": "반만"})
        cut = b'data: {"choices": [{"delta": {"content": ""}, "finish_reason": "length"}]}\n'
        for name, lines in (("closed early", whole[:3]), ("token limit", [*whole[:3], cut, *whole[3:]])):
            self.assertNotIn("END", self.stream(lines), name)
        stop = b'data: {"choices": [{"delta": {}, "finish_reason": "stop"}]}\n'
        self.assertIn("END", self.stream([*whole[:3], stop]), "a server that says it is done may leave out the last line")

    def test_a_model_that_refuses_the_effort_is_asked_again_without_it(self):
        out = self.stream(http_error("u", 400, "bad"), self.lines({"content": "네"}))
        self.assertEqual("".join(out), "네END")
        self.assertEqual([(p["model"], p.get("reasoning_effort")) for p in self.asked],
                         [("datamaker/bunker-flash", "none"), ("datamaker/bunker-flash", None)])


if __name__ == "__main__":
    unittest.main()
