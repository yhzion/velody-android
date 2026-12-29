"""A public product may get a second look. No test contacts a model or reads its credentials."""

import base64
import json
import os
import tempfile
import threading
import time
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest, lookup
from test_stage_finder import finder, picture

import photo_choice as choice


TOKEN = "VELODY_CLEF_PHOTOS_TOKEN_FILE"


def decision(*values):
    return {"model": "clef-2-bf16", "answers": {str(i): {"type": "noul", "noul": p} for i, p in enumerate(values, 1)}}


class SelectiveTest(StageTest):
    def setUp(self):
        super().setUp()
        self.enterContext(mock.patch.dict(os.environ, {TOKEN: "test-bridge-token"}))
        self.post = self.enterContext(mock.patch.object(choice, "_post", return_value=decision(0.01, 0.99)))
        self.addCleanup(self.idle)

    def idle(self):
        self.assertTrue(choice._slot.acquire(timeout=2), "the previous search kept the only second opinion")
        choice._slot.release()

    def test_a_fast_clear_first_choice_costs_no_second_request(self):
        self.assertEqual(choice.product_marks(b"board", 2, lambda: {2}), {2})
        self.post.assert_not_called()

    def test_a_failed_worker_start_keeps_the_ordinary_result_exactly_once(self):
        real = threading.Thread.start
        for failure in (1, 2):
            starts = 0

            def launch(thread):
                nonlocal starts
                starts += 1
                if starts == failure:
                    raise RuntimeError("cannot start a worker")
                real(thread)

            ordinary = mock.Mock(return_value={1})
            with mock.patch.object(threading.Thread, "start", launch):
                self.assertEqual(choice.product_marks(b"sheet", 2, ordinary), {1})
            ordinary.assert_called_once_with()
            self.assertEqual(starts, failure)
            self.post.assert_not_called()
            self.idle()

    def test_a_rejected_first_choice_can_be_restored(self):
        self.assertEqual(choice.product_marks(b"board", 2, lambda: {1}), {2})
        self.post.assert_called_once()

    def test_a_slow_first_check_can_lose_without_delaying_the_next_search(self):
        finish = threading.Event()
        self.addCleanup(finish.set)

        def delayed():
            finish.wait(4)
            return {1}

        self.assertEqual(choice.product_marks(b"old", 2, delayed), {2})
        self.assertEqual(choice.product_marks(b"next", 2, lambda: {1}), {1})
        self.post.assert_called_once()
        finish.set()
        self.idle()
        self.assertEqual(choice.product_marks(b"new", 2, lambda: {1}), {2})
        self.assertEqual(self.post.call_count, 2)

    def test_when_the_first_choice_clears_during_a_second_look_we_do_not_wait_for_it(self):
        asked, finish = threading.Event(), threading.Event()
        self.addCleanup(finish.set)

        def late(*args):
            asked.set()
            finish.wait(4)
            return decision(0.98, 0.01)

        def ordinary():
            return set() if asked.wait(2) else {1}

        self.post.side_effect = late
        start = time.monotonic()
        self.assertEqual(choice.product_marks(b"board", 2, ordinary), set())
        self.assertLess(time.monotonic() - start, 1.8)
        self.assertTrue(asked.is_set())

    def test_both_unresponsive_checks_share_the_original_deadline(self):
        finish = threading.Event()
        self.addCleanup(finish.set)
        self.post.side_effect = lambda *_: finish.wait(5) and decision(0.01, 0.99)
        start = time.monotonic()
        with self.assertRaises(TimeoutError):
            choice.product_marks(b"board", 2, lambda: finish.wait(5) and set())
        self.assertLess(time.monotonic() - start, 2.85)
        self.post.assert_called_once()

    def test_unusable_responses_do_not_reverse_an_existing_rejection(self):
        for reply in (
            None,
            {},
            decision(0.01),
            decision(0.01, 0.01, 0.01),
            decision(0.01, 0.45),
            decision(0.01, True),
            decision(0.01, "0"),
            decision(0.01, -1),
            decision(0.01, 2),
            decision(0.01, float("nan")),
            decision(0.01, float("inf")),
            {**decision(0.01, 0.98), "model": "other"},
            {"model": "clef-2", "answers": {"1": {}, "2": None}},
            {"model": "clef-2", "answers": {"1": {"type": "choice", "noul": 0}, "2": {"type": "noul", "noul": 1}}},
        ):
            with self.subTest(reply=reply):
                self.post.return_value = reply
                self.assertEqual(choice.product_marks(b"board", 2, lambda: {1}), {1})
        self.post.side_effect = ConnectionRefusedError
        self.assertEqual(choice.product_marks(b"board", 2, lambda: {1}), {1})

    def photos(self, sources, *, product=True, marked=None, accept=True, free=True):
        pictures = [picture(i, (180, 130)) for i in range(len(sources))]
        for shot in pictures:
            shot.info["comment"] = b"private-original-metadata"
        records = [{"title": "private-caption", "source": source, "url": f"https://photo.invalid/{i}.jpg", "thumb": str(i)} for i, source in enumerate(sources)]

        def ask(prompt, *_):
            if "Wanted:" in prompt:
                return {"best": list(range(1, len(sources) + 1)) if accept else [], "whole": []}
            if isinstance(marked, Exception):
                raise marked
            return {"marked": marked}

        with (
            mock.patch.multiple(
                finder,
                pokemon=lambda *_: [],
                illustrations=lambda *_: [],
                lead=lambda *_: [],
                web=lambda *_: records,
                small=lambda i: pictures[int(i)],
                keep_photo=lambda p: p["thumb"] + ".jpg",
                ask=ask,
            ),
            mock.patch.object(finder.painter, "cut", lambda k, *_: "cut-" + k),
        ):
            if product:
                return lookup.product_photos("비공개 검색어", "private-query")
            return lookup.photos("비공개 검색어", "private-query", free=free)

    def test_only_redrawn_thumbnails_of_public_candidates_leave_the_finder(self):
        result = self.photos(["one.invalid", "Wikipedia", "three.invalid"], marked=[1])
        self.assertEqual(result, [{"key": "cut-0.jpg", "kind": "photo", "source": "one.invalid", "of": "비공개 검색어"}])
        payload, _, _ = self.post.call_args.args
        self.assertEqual(set(payload), {"state", "images", "questions", "model"})
        self.assertEqual(set(payload["questions"]), {"1", "2"})
        self.assertEqual(payload["model"], "clef-2")
        (board,) = payload["images"]
        self.assertTrue(board.startswith("data:image/jpeg;base64,"))
        data = base64.b64decode(board.split(",")[1], validate=True)
        self.assertEqual(data, finder.sheet([picture(i, (180, 130)) for i in (0, 2)], 3, 480))
        self.assertNotIn(b"private-original-metadata", data)
        text = json.dumps(payload, ensure_ascii=False)
        for private in ("private-query", "private-caption", "비공개 검색어", ".invalid", "test-bridge-token"):
            self.assertNotIn(private, text)

    def test_a_compact_board_maps_back_to_the_original_candidates(self):
        self.post.return_value = decision(0.99, 0.01)
        result = self.photos(["one.invalid", "Wikipedia", "three.invalid"], marked=[1, 2])
        self.assertEqual([p["source"] for p in result], ["Wikipedia"])
        self.post.assert_called_once()

    def test_a_failed_mark_check_never_shows_an_unchecked_photo(self):
        self.post.side_effect = TimeoutError
        self.assertEqual(self.photos(["one.invalid", "two.invalid"], marked=TimeoutError()), [])
        self.assertEqual(self.photos(["one.invalid", "two.invalid"], marked="not a list"), [])
        self.assertEqual([p["source"] for p in self.photos(["one.invalid", "Wikipedia"], marked=TimeoutError())], ["Wikipedia"])

    def test_only_a_product_with_a_disputed_first_photo_is_eligible(self):
        sources = ["one.invalid", "two.invalid"]
        self.assertEqual(self.photos(sources, marked=[1], accept=False), [])
        self.assertEqual([p["source"] for p in self.photos(sources, product=False, marked=[1])], ["two.invalid"])
        self.assertEqual([p["source"] for p in self.photos(sources, product=False, free=False, marked=[1])], ["two.invalid"])
        self.assertEqual([p["source"] for p in self.photos(["Wikipedia", *sources], marked=[1])], ["Wikipedia"])
        with mock.patch.dict(os.environ, {TOKEN: ""}):
            self.assertEqual([p["source"] for p in self.photos(sources, marked=[1])], ["two.invalid"])
            self.assertEqual([p["source"] for p in self.photos(sources, marked=["1", 0, 3])], ["one.invalid"])
            self.assertEqual([p["source"] for p in self.photos(sources, marked=[1, 3])], ["two.invalid"])
        self.post.assert_not_called()


class TransportTest(StageTest):
    def test_only_the_loopback_bridge_gets_the_credential_and_never_follows_a_redirect(self):
        token = Path(self.enterContext(tempfile.TemporaryDirectory())) / "trial.token"
        token.write_text("synthetic-token\n")
        with mock.patch.object(choice.http.client, "HTTPConnection") as connect:
            client = connect.return_value
            reply = client.getresponse.return_value.__enter__.return_value
            reply.status, reply.length = 200, 0
            reply.read.return_value = json.dumps(decision(0.01)).encode()
            self.assertEqual(choice._marks(b"sheet", 1, str(token), time.monotonic() + 1), set())
            self.assertEqual(connect.call_args.args, ("127.0.0.1", 8193))
            method, path, body, headers = client.request.call_args.args
            self.assertEqual((method, path), ("POST", "/v1/systemone"))
            self.assertNotIn(b"synthetic-token", body)
            self.assertEqual(headers["Authorization"], "Bearer synthetic-token")
            for status, data, left in ((307, b"", 0), (429, b"", 0), (200, b"broken", 0), (200, b" " * 33000 + json.dumps(decision(0.01)).encode(), 0), (200, json.dumps(decision(0.01)).encode(), 1)):
                reply.status, reply.length, reply.read.return_value = status, left, data
                self.assertIsNone(choice._marks(b"sheet", 1, str(token), time.monotonic() + 1))
            self.assertEqual(connect.call_count, 6)
            self.assertEqual(client.close.call_count, 6)
