import asyncio
import json
import time
from contextlib import asynccontextmanager
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, patch

import actions
import job_queue


class QueueTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "queue.json"

    def test_signing_vector(self):
        key = job_queue.queue_key(b" example-token\n")
        self.assertEqual(key.hex(), "79adef1a7b70c040202518e1d0ca2e5a9e5d38551682f78dd3d4adb298778911")
        with patch.object(job_queue.time, "time", return_value=1234567890), patch.object(job_queue, "uuid4", return_value=SimpleNamespace(hex="0123456789abcdef" * 2)):
            headers, proof = job_queue.sign(key, "POST", "/v1/jobs", b"{}")
        self.assertEqual(headers["Authorization"], "Velody-Queue 8b7d6eb906b02c0a998dbbda29e135553b720309a2152efa7c726d070419afec")
        self.assertEqual(proof, "b37c8de5b6e5e611bf7c995c7e38e842f1632c1c601842c9536a0f185421ca5e")

    async def test_outbox_survives_restart(self):
        original = job_queue.JobQueue(self.path)
        self.assertEqual((await original.submit({"device": "fold", "title": "Garden"})).code, "unavailable")
        restarted = job_queue.JobQueue(self.path)
        call = AsyncMock(return_value=(200, {"latest_seq": 1, "jobs": []}))
        with patch.object(restarted, "_call", call):
            await restarted._handshake()
        [(key, row)] = restarted._data["orders"].items()
        self.assertTrue(key.startswith("g-"))
        self.assertEqual(row["body"], '{"device":"fold","title":"Garden"}')
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)

    def test_rejects_health_without_proof(self):
        response = SimpleNamespace(status=200, getheader=lambda *_: "0" * 64)
        with patch.object(job_queue, "_key", return_value=b"test"), patch.object(job_queue.http.client, "HTTPConnection") as connection:
            connection.return_value.getresponse.return_value = response
            with self.assertRaisesRegex(OSError, "proof"):
                job_queue.health()

    def test_pills_merge_in_one_round(self):
        agents = [SimpleNamespace(id=jid, order=jid, state="working", waits=asks, launched=runs, private=False) for jid, asks, runs in [("agent-ask", True, True), ("agent-run", False, True)]]
        queue = [{"id": "queue-ask", "s": "ask", "do": "job_ask"}, {"id": "queue-wait", "s": "wait"}]
        self.assertEqual([row["id"] for row in actions.queue_of(agents, queue)], ["queue-ask", "agent-run", "queue-wait", "agent-ask"])

    async def test_episode_order_survives_missing_outbox(self):
        queue = job_queue.JobQueue(self.path)
        queue._episode = lambda: ("velody-pod-" + "1" * 32, 95)
        call = AsyncMock(return_value=(200, {"latest_seq": 1, "jobs": []}))
        with patch.object(queue, "_call", call):
            await queue._handshake()
        call.assert_awaited_once_with("GET", "/v1/jobs?order_no=95&after=0&episode=velody-pod-" + "1" * 32)
        self.assertEqual(job_queue._load(self.path)["order_no"], 95)

    async def test_submit_does_not_pass_an_unanswered_order(self):
        queue = job_queue.JobQueue(self.path)
        await queue.submit({"device": "fold", "title": "First"})
        queue._ready = True
        sent = []

        async def send(key, *, retry, caller=None):
            sent.append(queue._data["orders"][key]["title"])
            return job_queue.Answer("unavailable")

        with patch.object(queue, "_send", send):
            self.assertEqual((await queue.submit({"device": "fold", "title": "Second"})).code, "unavailable")
        self.assertEqual(sent, ["First"])

    async def test_tick_does_not_pass_an_unanswered_order(self):
        queue = job_queue.JobQueue(self.path)
        for title in ("First", "Second"):
            await queue.submit(dict(device="fold", title=title))
        queue._ready = True
        sent = []

        async def send(key, *, retry, caller=None):
            sent.append(queue._data["orders"][key]["title"])
            return job_queue.Answer("unavailable")

        with patch.object(queue, "_send", send), patch.object(asyncio, "sleep", side_effect=asyncio.CancelledError):
            with self.assertRaises(asyncio.CancelledError):
                await queue._tick()
        self.assertEqual(sent, ["First"])

    def outbox(self, *, orders=(), jobs=()):
        """A client file with these orders (key, sent, age) and jobs on their way to the fold."""
        body = json.dumps(dict(kind="podcast", title="Garden", device="fold", match_key="podcast:fold"))
        job_queue._save(self.path, dict(
            after=0, order_no=0, told={},
            orders={key: dict(device="fold", title="Garden", body=body, at=time.time() - age, **({"sent": True} if sent else {})) for key, sent, age in orders},
            open={jid: dict(device="fold", kind="podcast", title="Garden", match="podcast:fold") for jid in jobs}))
        queue = job_queue.JobQueue(self.path)
        queue._data = job_queue._load(self.path)
        return queue

    def line(self, queue, answers):
        """A queue that answers each call by ``answers``; returns the calls as they come."""
        calls = []

        @asynccontextmanager
        async def connect():
            yield None, None, b"test"

        async def exchange(reader, writer, key, method, target, *args, **kwargs):
            calls.append(f"{method} {target.partition('?')[0]}")
            return answers(calls[-1])

        for name, value in (("_connect", connect), ("_exchange", exchange)):
            patcher = patch.object(queue, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        return calls

    async def test_what_is_taken_back_is_in_no_view_and_stays_so_over_a_restart(self):
        jid, sent, unsent = "q-" + "1" * 32, "g-" + "2" * 32, "g-" + "3" * 32
        queue = self.outbox(orders=[(sent, True, job_queue.ORDER_S), (unsent, False, 0)], jobs=[jid])
        queue._cache, queue._last = {jid: dict(id=jid, device="fold", kind="podcast")}, time.monotonic()
        async with queue._lock:  # the line is held by a queue that hangs
            for id in (jid, sent, unsent):
                await queue.stop(id)
            self.assertEqual((queue.jobs(), queue.pending("fold"), queue.making("fold", "podcast")), ([], [], False))
        restarted = job_queue.JobQueue(self.path)
        restarted._data = job_queue._load(self.path)
        await restarted._expire()
        self.assertEqual((list(restarted._data["orders"]), restarted.taken_back(sent), restarted.taken_back(jid)), ([sent], True, True))
        self.assertNotIn("dropped", restarted._data["orders"][sent])
        self.assertEqual((restarted.pending("fold"), restarted.unseen("fold"), restarted.making("fold", "podcast")), ([], [], False))

    async def test_a_stop_goes_before_the_orders_and_holds_back_its_own_kind(self):
        jid = "q-" + "1" * 32
        queue = self.outbox(jobs=[jid])
        queue._ready = True
        reach = [503]
        calls = self.line(queue, lambda call: (reach[0], {}) if call.endswith("cancel") else (201, {"id": "q-" + "2" * 32}))
        await queue.stop(jid)
        answer = await queue.submit(dict(kind="podcast", title="Pond", device="fold", match_key="podcast:fold"))
        self.assertEqual((answer.code, calls), ("unavailable", [f"POST /v1/jobs/{jid}/cancel"]))
        self.assertTrue(queue.waits(answer.id))
        reach[0] = 200
        calls.clear()
        async with queue._lock:
            await queue._send_orders()
        self.assertEqual(calls, [f"POST /v1/jobs/{jid}/cancel", "POST /v1/jobs"])
        self.assertFalse(queue.waits(answer.id))

    async def test_an_order_taken_back_names_its_job_before_any_end_is_handed_out(self):
        jid, key = "q-" + "1" * 32, "g-" + "2" * 32
        queue = self.outbox(orders=[(key, True, job_queue.ORDER_S)])
        queue._back.add(key)
        ended = dict(id=jid, device="fold", title="Garden", kind="podcast", state="succeeded", s=None)

        def answers(call):
            if call == "GET /v1/jobs":
                return 200, dict(latest_seq=1, jobs=[ended | dict(order_no=1)])
            return (201, {"id": jid}) if call == "POST /v1/jobs" else (409, {"error": "terminal"})

        calls = self.line(queue, answers)
        await queue._handshake()
        self.assertEqual(calls, ["GET /v1/jobs", "POST /v1/jobs", f"POST /v1/jobs/{jid}/cancel"])
        self.assertTrue(queue.taken_back(jid))

    async def test_a_job_that_a_restore_brought_back_is_cancelled_again(self):
        jid = "q-" + "1" * 32
        queue = self.outbox(jobs=[jid])
        queue._back.add(jid)
        queue._answered.add(jid)
        job = dict(id=jid, device="fold", title="Garden", kind="podcast", state="queued", s="wait", strict=False, order_no=1)
        calls = self.line(queue, lambda call: (200, dict(latest_seq=1, jobs=[job]) if call == "GET /v1/jobs" else {"state": "cancelling"}))
        await queue._handshake()
        self.assertEqual(calls, ["GET /v1/jobs", f"POST /v1/jobs/{jid}/cancel"])

    async def test_no_end_is_handed_out_while_a_taken_back_order_has_not_named_its_job(self):
        jid, key = "q-" + "1" * 32, "g-" + "2" * 32
        queue = self.outbox(orders=[(key, True, 0)])
        queue._back.add(key)
        ends, reach = [], [503]
        queue._ended = ends.append
        job = dict(id=jid, device="fold", title="Garden", kind="podcast", state="succeeded", strict=False, order_no=1, effects=[], ended_at="2026-12-28T00:00:00Z")

        def answers(call):
            if call == f"GET /v1/jobs/{jid}":
                return 200, job
            return (reach[0], {"id": jid}) if call == "POST /v1/jobs" else (409, {"error": "terminal"})

        self.line(queue, answers)
        await queue._inspect(jid)
        self.assertEqual((ends, list(queue._again)), ([], [jid]))
        reach[0] = 201
        await queue._send_orders()
        await queue._inspect(jid)
        self.assertEqual([end.id for end in ends], [jid])

    async def test_an_episode_that_a_told_cannot_name_brings_a_new_handshake(self):
        jid, episode = "q-" + "1" * 32, "velody-pod-" + "1" * 32
        queue = self.outbox()
        queue._ready = True
        queue._data["told"] = {jid: dict(state="succeeded", episode=episode, order_no=1)}
        queue._episode = lambda: (episode, 2)  # saved last, though another phone's job has the later number
        self.line(queue, lambda call: (200, {}))
        await queue._ack(jid)
        self.assertEqual((queue._ready, queue._data["told"]), (False, {}))

    async def test_she_says_that_it_stops_only_once_that_is_written(self):
        a, queue, phone = self.gateway()
        jid = "q-" + "1" * 32
        queue._data = dict(after=0, order_no=0, orders={}, told={}, open={jid: dict(device="fold", kind="podcast", title="Garden", match="podcast:fold")})
        stop = await a.check_job(phone, SimpleNamespace(jobs=[], queued=queue.unseen("fold"), overheard=False), {"stop": 1})
        with patch.object(actions, "save_state"):
            with patch.object(job_queue, "_save", side_effect=OSError), self.assertRaises(actions.Refused):
                await stop.run(phone)
            self.assertEqual((a.state["podcasts_asked"], queue.taken_back(jid)), ({"fold": False}, True))
            await stop.run(phone)
        self.assertTrue(job_queue._load(self.path)["open"][jid]["back"])

    async def test_what_he_took_back_does_not_begin_though_he_asks_anew(self):
        a, queue, _ = self.gateway()
        jid = "q-" + "1" * 32
        queue._data = dict(after=0, order_no=0, orders={}, told={}, open={jid: dict(device="fold", kind="podcast", title="Garden", match="podcast:fold")})
        await queue.stop(jid)
        a.state.update(podcasts_asked={"fold": True})  # asked again, of the same phone
        job = job_queue.Ended(jid, "fold", "Garden", "succeeded", "podcast", False, time.time(), 1, {"id": "episode"}, "", ())
        said = []

        async def speak(session, news):
            await news(session)

        voice = Mock(done=AsyncMock(return_value=True), add=said.append)
        with patch.object(a, "deliver", lambda device, news, *args: speak(a.phones[device], news)), patch.object(a, "alone", AsyncMock()), \
                patch.object(actions.answer, "Voice", return_value=voice), patch.object(a, "air", new_callable=AsyncMock) as air, \
                patch.object(actions, "save_state"), patch.object(actions, "_sync_state_file", return_value=True), patch.object(queue, "told"):
            await a._queue_end(job)
        self.assertEqual(said, [actions.PODCAST_MADE])
        air.assert_not_awaited()

    async def test_secrets_in_decoded_keys_and_values(self):
        for request in ({"about": "memo\npassword: hunter2"}, {"nested": [{"memo\tpassword: hunter2": 1}]}):
            with self.subTest(request=request):
                queue = job_queue.JobQueue(self.path)
                self.assertEqual((await queue.submit(dict(device="fold", title="Garden", request=request))).code, "secret")
                self.assertFalse(self.path.exists())

    async def test_decision_answer_lost_after_write(self):
        queue = job_queue.JobQueue(self.path)
        queue._ready = True
        writer = Mock(drain=AsyncMock())
        reader = Mock(readuntil=AsyncMock(side_effect=EOFError))

        @asynccontextmanager
        async def connection():
            yield reader, writer, b"test"

        with patch.object(queue, "_connect", connection):
            result = await queue.decline("q-" + "1" * 32, 1)
        writer.write.assert_called_once()
        self.assertEqual(result.code, "unknown")

    async def test_restored_active_job_can_be_told_again(self):
        jid = "q-" + "1" * 32
        row = dict(id=jid, device="fold", title="Garden", kind="file_task", strict=True, order_no=3, effects=[])
        failed = row | dict(state="failed", ended_at="2026-12-27T00:00:00Z")
        active = row | dict(state="running", s="run")
        restored = row | dict(state="succeeded", ended_at="2026-12-27T01:00:00Z")
        for snapshot in (False, True):
            with self.subTest(snapshot=snapshot):
                queue = job_queue.JobQueue(self.path)
                queue._data = dict(after=0, order_no=0, orders={}, told={})
                ends = []
                queue._ended = ends.append
                middle = dict(latest_seq=1, jobs=[active]) if snapshot else active
                with patch.object(queue, "_call", side_effect=[(200, failed), (200, middle), (200, restored)]):
                    await queue._inspect(jid)
                    if snapshot:
                        await queue._handshake()
                    else:
                        await queue._inspect(jid)
                    await queue._inspect(jid)
                self.assertEqual([job.state for job in ends], ["failed", "succeeded"])

    async def test_outcome_told_before_a_restore_is_told_again(self):
        jid = "q-" + "1" * 32
        queue = job_queue.JobQueue(self.path)
        queue._data, queue._ready, ends = dict(after=0, order_no=0, orders={}, told={}), True, []
        queue._ended = ends.append
        ended = dict(id=jid, device="fold", title="Garden", kind="file_task", strict=False, order_no=3, effects=[], state="succeeded", ended_at="2026-12-27T00:00:00Z")
        with patch.object(queue, "_call", side_effect=[(200, ended), (200, {}), (200, dict(latest_seq=9, jobs=[ended | {"s": None}])), (200, ended)]):
            await queue._inspect(jid)
            queue.told(jid)
            await asyncio.gather(*queue._tasks)
            await queue._handshake()  # an older copy, which does not know that it was told
            self.assertEqual(list(queue._again), [jid])
            await queue._inspect(jid)
        self.assertEqual([job.state for job in ends], ["succeeded", "succeeded"])

    def gateway(self):
        queue = job_queue.JobQueue(self.path)
        with patch.object(actions, "load_state", return_value={}):
            a = actions.Actions(SimpleNamespace(memory=None), queue=queue, stage=Mock())
        phone = SimpleNamespace(device="fold", closed=False, context={}, has_guests=lambda: False, silent=False, music_playing=False, last_active=0, connected_at=0)
        a.phones[phone.device] = phone
        return a, queue, phone

    async def test_podcast_does_not_start_after_stop_during_news(self):
        a, _, _ = self.gateway()
        track = {"id": "episode"}
        a.state.update(episode=track, episode_order=1)

        async def tell(*args, **kwargs):
            a._generation["fold"] = 1
            return True

        with patch.object(actions, "tell_about", tell), patch.object(a, "air", new_callable=AsyncMock) as air:
            await a._queue_news("fold", "Garden", {"state": "succeeded"}, time.time(), track=track, mark=("episode", 1))
        air.assert_not_awaited()

    async def test_queue_news_names_outcome_without_model(self):
        a, queue, _ = self.gateway()
        job = job_queue.Ended("id", "fold", "Garden", "expired", "podcast", False, time.time(), 1, None, "", ())
        order = job_queue.Dropped("key", "fold", "Cookbook", "unknown", time.time())
        with patch.object(actions, "tell_about", AsyncMock(return_value=True)) as tell, patch.object(queue, "told"), patch.object(queue, "forget"):
            await a._queue_end(job)
            await a._queue_drop(order)
        expired, dropped = (call.kwargs["plain"] for call in tell.await_args_list)
        self.assertIn("Garden", expired)
        self.assertIn("기한", expired)
        self.assertIn("Cookbook", dropped)
        self.assertIn("도착했는지", dropped)

    async def test_stale_press_reopens_without_deciding(self):
        a, queue, _ = self.gateway()
        jid = "q-" + "1" * 32
        job = dict(id=jid, device="fold", strict=False, title="Garden", state="awaiting_user", effects=[dict(n=1, state="proposed", payload_text="new payload")])
        with patch.object(queue, "inspect", AsyncMock(return_value=job)), patch.object(queue, "approve", new_callable=AsyncMock) as approve:
            await a._queue_press("fold", "job_answer", f"yes:{jid}:1:old")
        approve.assert_not_awaited()
        self.assertEqual(a.stage.card.call_args.args[1]["text"], "new payload")

    async def test_a_press_while_the_queue_is_away_says_so_and_the_question_opens_later(self):
        a, queue, _ = self.gateway()
        queue._data = job_queue._load(self.path)
        jid = "q-" + "1" * 32
        job = dict(id=jid, device="fold", strict=False, title="Garden", kind="file_task", state="awaiting_user", order_no=0, effects=[dict(n=1, state="proposed", payload_text="payload")])
        answers = [(503, {"error": "busy"}), (200, job)]
        calls = self.line(queue, lambda call: answers.pop(0))
        # not reconnected yet, then connected to a service that cannot answer, then well
        for ready, said in ((False, "지금은 대기열에 닿지 않아요."), (True, "지금은 대기열에 닿지 않아요."), (True, "payload")):
            queue._ready = ready
            await a._queue_press("fold", "job_ask", jid)
            self.assertEqual(a.stage.card.call_args.args[1]["text"], said)
        self.assertEqual(calls, [f"GET /v1/jobs/{jid}"] * 2)
        # a job the queue does not have is another answer
        answers.append((404, {"error": "not_found"}))
        await a._queue_press("fold", "job_ask", jid)
        self.assertEqual(a.stage.card.call_args.args[1]["text"], "지금 확인할 수 있는 질문이 없어요.")

    async def test_press_on_closed_or_guest_line_gets_safe_card(self):
        for closed in (True, False):
            with self.subTest(closed=closed):
                a, queue, phone = self.gateway()
                phone.closed, phone.has_guests = closed, lambda: not closed
                with patch.object(queue, "inspect", new_callable=AsyncMock) as inspect:
                    await a._queue_press("fold", "job_ask", "0")
                inspect.assert_not_awaited()
                self.assertEqual(a.stage.card.call_args.args[1]["buttons"], [])

    async def test_question_is_withdrawn_when_job_stops_asking(self):
        a, queue, phone = self.gateway()
        a._queue("fold")
        a.stage.card_away.reset_mock()
        jid = "q-" + "1" * 32
        job = dict(id=jid, device="fold", strict=False, title="Garden", state="awaiting_user", effects=[dict(n=1, state="proposed", payload_text="payload")])
        with patch.object(queue, "inspect", AsyncMock(return_value=job)):
            await a._queue_press("fold", "job_ask", jid)
        self.assertTrue(phone.context.get("queue_choices"))
        a._queue("fold")
        a.stage.card_away.assert_called_once_with("fold", "job-ask")
        self.assertFalse(phone.context.get("queue_choices"))

    async def test_button_press_survives_immediate_read_receipt(self):
        a, queue, phone = self.gateway()
        jid = "q-" + "1" * 32
        value = f"no:{jid}:1"
        phone.context["queue_choices"] = {value}
        with patch.object(queue, "decline", AsyncMock(return_value=job_queue.Answer())) as decline:
            a.on_support("fold", {"do": "job_answer", "value": value})
            a.on_support("fold", {"do": "card_read", "value": "job-ask"})
            await asyncio.gather(*a._background)
        decline.assert_awaited_once_with(jid, 1)

    def test_first_queue_refresh_clears_only_prior_queue_card(self):
        for has_queue in (False, True):
            with self.subTest(has_queue=has_queue):
                a, _, _ = self.gateway()
                if not has_queue:
                    a.queue = None
                agent = SimpleNamespace(id="agent", order="Garden", state="working", launched=True, waits="", private=False, device="fold")
                a.agent = SimpleNamespace(recent=lambda: [agent])
                a._queue("fold")
                a._queue("fold")
                if has_queue:
                    a.stage.card_away.assert_called_once_with("fold", "job-ask")
                else:
                    a.stage.card_away.assert_not_called()
                a.stage.queue.assert_called_with("fold", actions.queue_of([agent]))

    def test_invalid_outbox_is_quarantined(self):
        defaults = dict(after=0, order_no=0, orders={}, told={})
        incomplete = {"g-" + "1" * 32: dict(body="{}", title="Garden", device="fold")}
        for bad in (dict(after=-1), dict(orders=incomplete)):
            with self.subTest(bad=bad):
                text = json.dumps(defaults | bad)
                self.path.write_text(text)
                self.assertEqual(job_queue._load(self.path), defaults)
                self.assertFalse(self.path.exists())
                self.assertEqual(self.path.with_suffix(".bad").read_text(), text)

    async def test_late_refusal_is_kept_after_submit_deadline(self):
        queue = job_queue.JobQueue(self.path)
        queue._ready = True
        sending, refused = asyncio.Event(), asyncio.Event()
        timers = []

        @asynccontextmanager
        async def connect():
            yield None, None, b"test"

        async def exchange(*args):
            sending.set()
            await refused.wait()
            return 429, {"error": "queue_full"}

        def call_later(delay, callback):
            timers.append((delay, callback))
            return Mock()

        with patch.object(queue, "_connect", connect), patch.object(queue, "_exchange", exchange):
            with patch.object(asyncio.get_running_loop(), "call_later", call_later):
                answer = queue.submit(dict(title="Garden", device="fold"))
            await sending.wait()
            [(delay, elapsed)] = timers
            self.assertEqual(delay, 6)
            elapsed()
            self.assertEqual(answer.result().code, "unavailable")
            refused.set()
            await asyncio.gather(*queue._tasks)
        dropped = []
        queue._drop = dropped.append
        await queue._expire()
        self.assertEqual([(row.title, row.code) for row in dropped], [("Garden", "queue_full")])

    async def test_order_that_cannot_be_kept_after_the_answer_is_said(self):
        queue = job_queue.JobQueue(self.path)
        timers, dropped = [], []
        queue._drop = dropped.append

        def call_later(delay, callback):
            timers.append(callback)
            return Mock()

        def no_room(path, data):
            raise OSError("disk full")

        with patch.object(asyncio.get_running_loop(), "call_later", call_later), patch.object(job_queue, "_save", no_room):
            await queue._lock.acquire()  # the handshake holds it for longer than the caller waits
            late = queue.submit(dict(title="Garden", device="fold"))
            [elapsed] = timers
            elapsed()
            queue._lock.release()
            await asyncio.gather(*queue._tasks)
            self.assertEqual(late.result().code, "unavailable")
            self.assertEqual([(row.title, row.device, row.code) for row in dropped], [("Garden", "fold", "gave_up")])

            in_time = await queue.submit(dict(title="Pond", device="fold"))
        self.assertEqual((in_time.code, len(dropped)), ("disk", 1))
