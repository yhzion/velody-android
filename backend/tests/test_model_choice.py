import io
import json
import sys
import tempfile
import unittest
import urllib.error
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_choice


def listed(id, context=1_000_000, inputs=("text", "image")):
    return {"id": id, "capabilities": {"context_length": context, "input_modalities": list(inputs)}}


def refusal(code, message=""):
    body = io.BytesIO(json.dumps({"error": {"message": message}}).encode())
    return urllib.error.HTTPError("http://x", code, "", {}, body)


class ModelChoiceTest(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.models = [
            listed("gpt-6.3-astra"),
            listed("anthropic/claude-haiku-5-5"),
            listed("anthropic/claude-fable-5-2"),
            listed("anthropic/claude-opus-5-5"),
            listed("anthropic/claude-opus-5-6"),
            listed("zai/glm-5"),
            listed("zai/glm-5.4"),
        ]
        self.answers = {}  # model id -> text or exception; "네" when absent
        for name, value in {
            "PATH": Path(home.name) / "velody" / "models.json",
            "_catalog": [],
            "_fetch_models": lambda: self.models,
            "post": self.post,
        }.items():
            patch = mock.patch.object(model_choice, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def post(self, url, payload, headers, timeout):
        answer = self.answers.get(payload["model"], "네")
        if isinstance(answer, Exception):
            raise answer
        return {"choices": [{"message": {"content": answer}}]}

    def ids(self):
        return [item["id"] for item in model_choice.catalog()]

    def test_catalog_lists_only_models_that_can_talk(self):
        self.models += [
            listed("opencode-console/gemini-3.8-flash-tts"),
            listed("opencode-console/gemini-nano-banana-3"),
            listed("opencode-console/voxtral-small-transcribe-3"),
            listed("opencode-console/bge-m3"),
            listed("opencode-console/minimax-h3-lite"),
            listed("opencode-console/jev-1.16"),
            listed("coralbricks/some-judge", context=16384),
            listed("coralbricks/some-ear", inputs=["audio"]),
            {"id": "anthropic/claude-mythos-5-2", "capabilities": {"output_modalities": ["text"]}},
            listed("opencode-go/minimax-m4"),
        ]
        ids = self.ids()
        self.assertEqual(len(ids), 9)
        self.assertIn("anthropic/claude-mythos-5-2", ids)  # says little about itself, yet talks
        self.assertIn("opencode-go/minimax-m4", ids)

    def test_the_default_leads_then_size_then_the_newest(self):
        with mock.patch.dict(model_choice.DEFAULTS, mind="anthropic/claude-opus-5-6"):
            ids = self.ids()
        self.assertEqual(ids, [
            "anthropic/claude-opus-5-6",
            "anthropic/claude-fable-5-2",
            "anthropic/claude-opus-5-5",
            "anthropic/claude-haiku-5-5",
            "gpt-6.3-astra",
            "zai/glm-5.4",
            "zai/glm-5",
        ])

    def test_a_provider_that_turns_everyone_away_goes_last(self):
        self.answers["gpt-6.3-astra"] = refusal(429)
        self.assertEqual(self.ids()[-1], "gpt-6.3-astra")

    def test_the_last_known_catalog_outlives_the_gateway(self):
        before = model_choice.catalog()

        def gone():
            raise urllib.error.URLError("refused")

        with mock.patch.object(model_choice, "_fetch_models", gone), \
                mock.patch.object(model_choice, "CATALOG_SECONDS", 0):
            self.assertEqual(model_choice.catalog(), before)
            with mock.patch.object(model_choice, "_catalog", []):
                self.assertEqual(model_choice.catalog(), [])

    def test_names_read_like_names(self):
        for id, name in {
            "local/dmvm-flash": "Mistral 5 Nano",
            "local/dmvm-nano": "Muse Glimmer 1.5",
            "openrouter/qwen4-35b-abliterated-free": "Qwen4 35B Uncensored Free",
            "anthropic/claude-opus-5-6": "Claude Opus 5.6",
            "anthropic/claude-haiku-4-5-20251001": "Claude Haiku 4.5",
            "gpt-6.3-astra": "GPT-6.3 Astra",
            "zai/glm-5-turbo": "GLM-5 Turbo",
            "coralbricks/deepseek-v4.1-flash-value": "DeepSeek V4.1 Flash",
            "fold8-npu/qwen4-35b-a3b": "Qwen4 35B A3B",
            "opencode-go/kimi-k3.1-pro": "Kimi K3.1 Pro",
        }.items():
            self.assertEqual(model_choice.readable(id), name)
        self.assertNotRegex(" ".join(model_choice.PROVIDERS.values()), "[가-힣]")

    def test_a_choice_is_kept_per_role(self):
        chosen = {"mind": "zai/glm-5.4", "screen": "zai/glm-5", "song": "anthropic/claude-opus-5-6", "dance": "zai/glm-5", "lyrics": "anthropic/claude-opus-5-6"}
        for role, model in chosen.items():
            self.assertIsNone(model_choice.choose(role, model))
        self.assertEqual(model_choice.current(), {**model_choice.DEFAULTS, **chosen})
        self.assertEqual(model_choice.pool("dance"), ["zai/glm-5", "zai/glm-5.4", "anthropic/claude-opus-5-6", "local/dmvm-flash", "local/dmvm-nano"])
        self.assertEqual(model_choice.pool("lyrics")[0], "anthropic/claude-opus-5-6", "and once only")
        self.assertEqual(len(model_choice.pool("lyrics")), 5)

    def test_what_others_say_around_him_is_never_handed_on_to_a_model_outside(self):
        for role in ("support", "notes"):
            with mock.patch.object(model_choice, "_rests", {}), mock.patch.object(model_choice, "ask", side_effect=OSError("down")) as ask, self.assertRaises(OSError):
                model_choice.answer(role, [], 10, 5)
            self.assertEqual([call.args[0] for call in ask.call_args_list], ["local/dmvm-flash", "local/dmvm-nano"])
            self.assertIsNone(model_choice.choose(role, "anthropic/claude-opus-5-6"))
            self.assertEqual(model_choice.pool(role), ["anthropic/claude-opus-5-6", "local/dmvm-flash", "local/dmvm-nano"], "his own choice counts, and only this workstation stands in for it")

    def test_a_file_from_before_a_role_had_its_own_model_is_still_good(self):
        model_choice.PATH.parent.mkdir(parents=True)
        model_choice.PATH.write_text('{"mind": "zai/glm-5.4", "screen": "zai/glm-5"}', encoding="utf-8")
        self.assertEqual(model_choice.chosen("song"), model_choice.DEFAULTS["song"])

    def test_a_model_is_tried_in_the_role_it_is_chosen_for(self):
        tried = []

        def post(url, payload, headers, timeout):
            tried.append((payload["messages"][-1]["content"], payload.get("reasoning_effort"), timeout))
            return {"choices": [{"message": {"content": '{"best": [5, 12, 15]}'}}]}
        with mock.patch.object(model_choice, "post", post):
            self.assertEqual([model_choice.choose(role, "zai/glm-5.4") for role in ("eyes", "fast", "lesson")], [None] * 3)
        looked, quick, lesson = tried[-3:]
        self.assertEqual([part["type"] for part in looked[0]], ["image_url", "text"])
        self.assertEqual((quick[1:], lesson[1:]), (("none", 2), ("low", 30)))

    def test_a_model_that_cannot_do_the_work_of_a_role_is_not_taken_for_it(self):
        for role, answer, reason in (
            ("eyes", "잘 모르겠어요", "The model didn't recognize the image."),
            ("eyes", '{"best": [4, 12, 15]}', "The model didn't recognize the image."),
            ("eyes", TimeoutError("timed out"), "Too slow for this role. The model didn't reply within 4 seconds."),
            ("eyes", refusal(415), "The model can't see images."),
            ("fast", TimeoutError("timed out"), "Too slow for this role. The model didn't reply within 2 seconds."),
        ):
            self.answers["zai/glm-5.4"] = answer
            with self.subTest(reason):
                self.assertEqual(model_choice.choose(role, "zai/glm-5.4"), f"Couldn't switch to GLM-5.4. {reason}")
                self.assertEqual(model_choice.current(), model_choice.DEFAULTS)

    def test_a_model_that_does_not_answer_changes_nothing_and_says_why(self):
        def limited_until(local):
            return refusal(429, f"weekly window, resets at {local.astimezone(timezone.utc):%Y-%m-%dT%H:%M:%SZ}.")

        for answer, reason in (
            (limited_until(datetime(2026, 12, 28, 12, 5, 33)), "Usage limit reached. It resets on Dec 28, 12:05 PM."),
            (limited_until(datetime(2026, 1, 3)), "Usage limit reached. It resets on Jan 3, 12:00 AM."),
            (refusal(429), "Too many requests. Try again shortly."),
            (refusal(402), "No credits left."),
            (refusal(401), "You're signed out."),
            (refusal(403), "You're signed out."),
            (refusal(415), "The model doesn't accept chat requests."),
            (refusal(503), "No response. Try again shortly."),
            (TimeoutError("timed out"), "Too slow for this role. The model didn't reply within 8 seconds."),
            (urllib.error.URLError(TimeoutError()), "Too slow for this role. The model didn't reply within 8 seconds."),
            (urllib.error.URLError(ConnectionRefusedError()), "Couldn't connect to the model server."),
            ({"text": "hello"}, "The reply was unreadable."),
            ("", "The reply was empty."),
        ):
            self.answers["zai/glm-5.4"] = answer
            with self.subTest(reason):
                self.assertEqual(model_choice.choose("mind", "zai/glm-5.4"), f"Couldn't switch to GLM-5.4. {reason}")
                self.assertEqual(model_choice.current(), model_choice.DEFAULTS)

    def test_a_model_outside_the_catalog_is_not_accepted(self):
        self.assertEqual(model_choice.choose("mind", "local/dmvm-flash"), "This model isn't listed right now.")
        self.assertEqual(model_choice.current(), model_choice.DEFAULTS)


class ShapedTest(unittest.TestCase):
    """What Glimmer is sent: it cannot be told not to think."""

    def sent(self, max_tokens, effort):
        asked = []

        def send(url, payload, headers, timeout):
            asked.append(payload)
            return {"choices": [{"message": {"content": "1"}}]}

        model_choice.ask(model_choice.DMVM_NANO, [{"role": "user", "content": "벨로디?"}], max_tokens, effort, 1, send)
        return asked[0]

    def test_anthropic_accepts_the_first_request_without_downgrading_other_efforts(self):
        efforts = []

        def send(url, payload, headers, timeout):
            efforts.append(payload.get("reasoning_effort"))
            if efforts[-1] == "none":
                raise refusal(400)
            if payload.get("reasoning_effort") == "minimal" and payload["max_tokens"] <= 180:
                return {"choices": [{"message": {"content": ""}, "finish_reason": "length"}]}
            return {"choices": [{"message": {"content": "ok"}}]}

        with mock.patch.object(model_choice, "_refused_efforts", set()):
            for effort in ("none", "low", "high", None):
                self.assertEqual(model_choice.ask(model_choice.SONNET, [{"role": "user", "content": "test"}], 100, effort, send=send), "ok")
        self.assertEqual(efforts, ["minimal", "low", "high", None])

    def test_a_verdict_is_answered_at_once_with_room_for_its_header_and_without_chance(self):
        payload = self.sent(2, "none")
        self.assertNotIn("reasoning_effort", payload)
        self.assertEqual(payload["messages"][-1], model_choice.FINISHED_THOUGHT)
        self.assertGreaterEqual(payload["max_tokens"], 5)  # " to=user" takes two, the digit and the end the rest
        self.assertEqual(payload["temperature"], 0)

    def test_an_effort_to_think_with_is_left_alone(self):
        payload = self.sent(60, "low")
        self.assertEqual(payload["reasoning_effort"], "low")
        self.assertEqual(payload["messages"], [{"role": "user", "content": "벨로디?"}])

    def test_what_it_writes_is_sampled_coolly_and_other_models_get_what_was_asked(self):
        payload = model_choice.shaped({"model": model_choice.DMVM_NANO, "messages": [{"role": "user", "content": "노래"}], "max_tokens": 100, "stream": True, "reasoning_effort": "none"})
        self.assertEqual(payload["temperature"], model_choice.DMVM_NANO_TEMPERATURE)
        asked = {"model": "zai/glm-5.4", "messages": [{"role": "user", "content": "안녕"}], "max_tokens": 2, "reasoning_effort": "none"}
        self.assertEqual(model_choice.shaped(asked), asked)


if __name__ == "__main__":
    unittest.main()
