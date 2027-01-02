package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.PhoneToolResult
import io.github.yhzion.velody.voice.ServerEvent.PhoneToolOffer
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import kotlin.concurrent.thread

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneApprovalTest {
    private class Rig : PhoneRuntime, PhoneAudio {
        val clock = TestCoroutineScheduler()
        val dispatcher = StandardTestDispatcher(clock)
        val scope = CoroutineScope(dispatcher)
        val played = CompletableDeferred<Boolean>()
        val quiet = CompletableDeferred<Boolean>()
        val frames = mutableListOf<JSONObject>()
        val calls = mutableListOf<PhoneCommand>()
        val answers = mutableListOf<ToolResult>()
        val callbacks = mutableListOf<(PhoneFinal) -> Unit>()
        var input: PhoneListener? = null
        var now = 50_000L
        var request = "37번 회선에서 01012345678로 비밀단어라는 문자를 보내 줘"
        var source = PhoneFinal.Source.OWNER_HOLD
        var link = 5L
        var device = "handset"
        var private = true
        var granted = true
        var verifier = true
        var targetMatches = true
        var audible = true
        var speak = ""
        var utterance = ""
        var protected = false
        var prepared: PhoneCommand? = null
        var replace: ((PhoneCommand) -> PhoneCommand)? = null
        var sent: (JSONObject) -> Boolean = { true }
        var onRecheck: () -> Unit = {}
        var onExecute: () -> Unit = {}
        var result: ToolResult = ToolResult.Sent(ToolResult.Delivery.NO_REPORT)
        val event = PhoneToolOffer("opaque", "challenge", PhoneToolMode.WRITE, link)
        val control = TaskControl(
            scope, { link }, send = { origin, text ->
                assertEquals(link, origin)
                val frame = JSONObject(text)
                frames.add(frame)
                sent(frame)
            }, vpn = { false }, parse = { _, _ -> error("must not delegate") },
            io = dispatcher, lookupTimers = dispatcher, elapsed = { now }, lookupReady = { private },
            phoneDevice = { device }, phoneEligible = { granted }, phoneRuntime = this, phoneAudio = this,
            phonePrompt = {
                object : PhonePrompt {
                    override suspend fun play(utterance: String, text: String): Boolean {
                        assertTrue(protected)
                        this@Rig.utterance = utterance
                        speak = text
                        return played.await()
                    }
                    override fun valid() = audible
                    override fun stop() { speak = "" }
                }
            },
        ).apply { bind(link, phoneTools = true); foreground(1, true) }

        override fun available() = verifier
        override fun takeOriginal(offer: PhoneToolOffer) = PhoneFinal(request, source, now - 500, now - 10)
        override suspend fun prepare(command: PhoneCommand): PhoneRuntime.Prepared {
            prepared = command
            return PhoneRuntime.Prepared(replace?.invoke(command) ?: command, { onRecheck(); targetMatches }) {
                calls.add(it)
                onExecute()
                result
            }
        }
        override fun localResult(result: ToolResult) { answers.add(result) }
        override fun listen(final: (PhoneFinal) -> Unit): PhoneListener {
            callbacks.add(final)
            return object : PhoneListener {
                override fun push(samples: ShortArray, count: Int) {
                    if (count > 0 && samples[0] > 0) final(approval())
                }
                override fun close() { input = null }
            }
        }
        override fun protect(): Boolean { protected = true; return true }
        override suspend fun clearEcho() = quiet.await()
        override fun listen(listener: PhoneListener): Boolean { input = listener; return true }
        override fun release() { protected = false }
        fun approval(text: String = "방금 들은 작업을 승인해", from: PhoneFinal.Source = source, start: Long = now) =
            PhoneFinal(text, from, start, now)
        fun run() = clock.runCurrent()
        fun start() { control.phoneOffer(event); run() }
        fun speakDone() { played.complete(true); run() }
        fun open() {
            start()
            speakDone()
            quiet.complete(true)
            run()
            assertEquals("phone_ready", frames.single().getString("type"))
            assertTrue(control.blocksCast)
            checkNotNull(input).push(shortArrayOf(0), 1)
        }
    }

    private fun withRig(body: Rig.() -> Unit) {
        val rig = Rig()
        try { rig.body() } finally { rig.scope.cancel() }
    }

    @Test fun onlyMatchingPlaybackAndEchoClearOpenOneFreshPrivateDecision() = withRig {
        start()
        assertEquals("37번 회선에서 번호 01012345678로 ‘비밀단어’ 문자를 보냅니다. 진행할까요?", speak)
        assertTrue(utterance.startsWith("challenge:"))
        assertTrue(frames.isEmpty())
        assertNull(input)
        now += 41_000
        speakDone()
        assertTrue(frames.isEmpty())
        assertNull(input)
        quiet.complete(true)
        run()
        val callback = callbacks.single()
        checkNotNull(input).push(shortArrayOf(1), 1)
        callback(approval())
        assertTrue(calls.isEmpty())
        run()
        assertSame(prepared, calls.single())
        assertEquals(PhoneArgs.Sms(37, "01012345678", "비밀단어"), calls.single().args)
        assertEquals(listOf("phone_ready", "phone_approval", "phone_completion"), frames.map { it.getString("type") })
        assertEquals("approved", frames[1].getString("authorization"))
        assertEquals("unverified", frames.last().getString("result"))
        for (f in frames) {
            assertEquals("opaque", f.getString("id"))
            assertEquals("challenge", f.getString("nonce"))
            assertFalse(listOf("비밀단어", "37", "01012345678", "sms.send", "보냅니다").any { it in f.toString() })
        }
        assertFalse(protected)
        assertNull(control.panel.value)
        assertNull(control.lookupAnswer.value)
        callback(approval())
        control.phoneOffer(event.copy(id = "different"))
        control.phoneOffer(event.copy(nonce = "different"))
        run()
        assertEquals(1, calls.size)
        assertEquals(listOf("revoked", "revoked"), frames.drop(3).map { it.getString("authorization") })
    }

    @Test fun changingOnlyTheModeOfAnActiveOfferReceivesRevoked() = withRig {
        open()
        control.phoneOffer(event)
        assertEquals(1, frames.size)
        control.phoneOffer(event.copy(mode = PhoneToolMode.READ))
        run()
        val refusal = frames.drop(1).single()
        assertEquals("phone_approval", refusal.getString("type"))
        assertEquals("revoked", refusal.getString("authorization"))
        assertEquals(event.id, refusal.getString("id"))
        assertEquals(event.nonce, refusal.getString("nonce"))
        assertTrue(calls.isEmpty())
    }

    @Test fun aDuplicateOfferDuringVerifierLossCannotResumeOnRecovery() = withRig {
        open()
        val queued = callbacks.single()
        verifier = false
        control.phoneOffer(event)
        verifier = true // No guard tick between the loss and the delayed microphone final.
        queued(approval())
        run()
        assertEquals(listOf("phone_ready", "phone_approval"), frames.map { it.getString("type") })
        assertEquals("revoked", frames.last().getString("authorization"))
        assertEquals(event.id, frames.last().getString("id"))
        assertEquals(event.nonce, frames.last().getString("nonce"))
        assertFalse(protected)
        assertTrue(calls.isEmpty())
    }

    @Test fun gatewayRestartClosesReusedPairWithoutDisturbingTheNextDecision() = withRig {
        open()
        val oldFinal = callbacks.single()
        control.bind(0)
        link++
        control.bind(link, phoneTools = true)
        frames.clear()
        val replay = event.copy(origin = link)
        control.phoneOffer(replay)
        run()
        val refusal = frames.single()
        assertEquals("phone_approval", refusal.getString("type"))
        assertEquals("revoked", refusal.getString("authorization"))
        assertEquals(event.id, refusal.getString("id"))
        assertEquals(event.nonce, refusal.getString("nonce"))
        assertFalse(protected)

        val fresh = replay.copy(id = "new", nonce = "fresh")
        control.phoneOffer(fresh)
        run()
        assertEquals("phone_ready", frames.last().getString("type"))
        val listener = checkNotNull(input)
        listener.push(shortArrayOf(0), 1)
        control.phoneOffer(fresh) // A live duplicate cannot revoke its own approval.
        control.phoneOffer(event) // Previous socket.
        oldFinal(approval())
        run()
        assertEquals(2, frames.size)
        assertTrue(calls.isEmpty())
        assertSame(listener, input)
        listener.push(shortArrayOf(1), 1)
        run()
        assertEquals(1, calls.size)
        assertEquals("approved", frames[2].getString("authorization"))
        assertEquals("phone_completion", frames.last().getString("type"))
        for (frame in frames.drop(1)) {
            assertEquals(fresh.id, frame.getString("id"))
            assertEquals(fresh.nonce, frame.getString("nonce"))
        }
    }

    @Test fun directReadReturnsOnlyStatusAndNoPrivateAnswerOrSpeech() = withRig {
        request = "미디어 음량 알려 줘"
        result = ToolResult.Answer("private-level")
        source = PhoneFinal.Source.OWNER_WAKE
        control.phoneOffer(event.copy(mode = PhoneToolMode.READ))
        run()
        assertEquals("volume.get", calls.single().tool.id)
        assertSame(result, answers.single())
        assertEquals(listOf("phone_ready", "phone_completion"), frames.map { it.getString("type") })
        assertFalse(frames.toString().contains("private-level"))
        assertEquals("", utterance)
    }

    @Test fun wrongLineUnnegotiatedAndReplayedOffersCannotIssueCommands() = withRig {
        control.phoneOffer(event.copy(origin = 2L))
        assertTrue(frames.isEmpty())
        source = PhoneFinal.Source.UNVERIFIED
        assertEquals(PhoneToolResult.UNAVAILABLE, control.phoneOffer(event))
        assertEquals("revoked", frames.single().getString("authorization"))
        source = PhoneFinal.Source.OWNER_HOLD
        control.bind(0)
        link++
        control.bind(link)
        control.phoneOffer(event.copy(origin = link, id = "another", nonce = "another-nonce"))
        run()
        assertEquals(1, frames.size)
        assertNull(prepared)
    }

    @Test fun eachWriteRequiresItsOwnSpokenActionAndCannotUseAGenericReply() {
        for (line in phoneToolRequests.lineSequence().filter { it.startsWith("W ") }) {
            val (_, id, text) = line.split(' ', limit = 3)
            for (approve in listOf(false, true)) withRig {
                val year = java.time.Year.now().value
                request = text.replace("2030년", "${year + 1}년").replace("2026년", "${year - 1}년")
                open()
                val resolved = requireNotNull(prepared) { id }
                assertEquals(id, resolved.tool.id)
                assertEquals(id, resolved.proposal, speak)
                assertTrue(id, calls.isEmpty())
                val callback = callbacks.single()
                callback(approval(if (approve) "방금 들은 작업을 승인해" else "네"))
                callback(approval())
                run()
                if (approve) assertSame(id, resolved, calls.single()) else assertTrue(id, calls.isEmpty())
                assertEquals(id, if (approve) "approved" else "declined", frames[1].getString("authorization"))
                assertFalse(id, frames.any { resolved.target in it.toString() || id in it.toString() })
            }
        }
    }

    @Test fun explicitApprovalRefersOnlyToTheJustHeardAction() {
        for (phrase in listOf("방금 들은 작업을 승인해", "벨로디 방금 들은 작업을 승인해", "헤이 벨로디 방금 들은 작업을 승인해")) withRig {
            open()
            callbacks.single()(approval(phrase))
            callbacks.single()(approval(phrase))
            run()
            assertSame(prepared, calls.single())
            assertEquals("approved", frames[1].getString("authorization"))
        }
        for (phrase in listOf("방금 들은 작업을 승인해 줬어", "방금 들은 작업을 승인해 라고 말했어", "방금 들은 작업을 승인해?")) withRig {
            open()
            callbacks.single()(approval(phrase))
            run()
            assertTrue(calls.isEmpty())
            assertEquals("declined", frames.last().getString("authorization"))
        }
    }

    @Test fun aLongProposalGetsTheFullReplyWindowButAnExpiredOfferCannotReopen() {
        for (duration in listOf(119_000L, 120_000L)) withRig {
            start()
            now += duration
            speakDone()
            quiet.complete(true)
            run()
            if (duration == 120_000L) {
                assertEquals("revoked", frames.single().getString("authorization"))
                assertNull(input)
                assertTrue(calls.isEmpty())
            } else {
                assertEquals("phone_ready", frames.single().getString("type"))
                now += 29_900
                requireNotNull(input).push(shortArrayOf(1), 1)
                run()
                assertSame(prepared, calls.single())
            }
        }
    }

    @Test fun slowListenerSetupCannotRestartAnExpiredWindow() = withRig {
        start()
        speakDone()
        sent = { if (it.getString("type") == "phone_ready") now += 30_000; true }
        quiet.complete(true)
        run()
        assertNull(input)
        assertFalse(protected)
        assertEquals("revoked", frames.last().getString("authorization"))
        assertTrue(calls.isEmpty())
    }

    @Test fun exactlyOneOfTwoFinalsWinsAt29900msButNeitherWinsAt30000ms() {
        for (delta in listOf(29_900L, 30_000L)) withRig {
            open()
            now += delta
            val callback = callbacks.single()
            val latch = CountDownLatch(1)
            val racers = List(2) { thread { latch.await(); callback(approval()) } }
            latch.countDown()
            racers.forEach { it.join() }
            run()
            assertEquals(if (delta < 30_000) 1 else 0, calls.size)
        }
    }

    @Test fun denialQuotedAsideGenericYesUntrustedAndPrePromptFinalNeverAuthorize() {
        for (text in listOf(
            "네", "응", "취소", "승인", "‘승인해’", "승인해 라고 말했어", "손전등 켜 줘", "거절합니다",
            "승인해", "승인해 줘", "승인합니다", "벨로디 승인해", "헤이 벨로디 승인해",
        )) withRig {
            open()
            callbacks.single()(approval(text))
            callbacks.single()(approval())
            run()
            assertEquals("declined", frames.last().getString("authorization"))
            assertTrue(calls.isEmpty())
        }
        for (prior in listOf(false, true)) withRig {
            open()
            callbacks.single()(if (prior) approval(start = now - 1) else approval(from = PhoneFinal.Source.UNVERIFIED))
            run()
            assertEquals("revoked", frames.last().getString("authorization"))
            assertTrue(calls.isEmpty())
        }
    }

    @Test fun invalidationDuringSpeechOrAfterConsumptionCannotResume() {
        val losses = listOf<Rig.() -> Unit>(
            { control.pause(1) }, { control.foreground(1, false) }, { control.foreground(2, true) },
            { control.casting(Any(), true) }, { control.open() }, { control.disablePhone() }, { control.close() },
            { control.bind(0); link++; control.bind(link, phoneTools = true) }, { device = "other" },
            { granted = false }, { private = false }, { audible = false }, { targetMatches = false },
        )
        for (at in 0..3) for (loss in losses) withRig {
            when (at) {
                0 -> control.phoneOffer(event)
                1 -> start()
                2 -> open()
                3 -> { open(); callbacks.single()(approval()) }
            }
            loss()
            played.complete(true)
            quiet.complete(true)
            clock.advanceTimeBy(150)
            run()
            control.foreground(1, true)
            private = true; granted = true; targetMatches = true; audible = true; device = "handset"
            callbacks.forEach { it(approval()) }
            run()
            assertTrue(calls.isEmpty())
            assertFalse(protected)
        }
    }

    @Test fun verifierLossAfterListenRevokesEvenWhenTheFinalWasAlreadyQueued() {
        for (loss in listOf("before final", "after final", "enqueue")) withRig {
            open()
            val callback = callbacks.single()
            if (loss == "before final") verifier = false
            if (loss == "enqueue") sent = {
                if (it.optString("authorization") == "approved") verifier = false
                true
            }
            callback(approval())
            // Restore before the queued worker runs to isolate the synchronous final check.
            if (loss == "before final") verifier = true
            if (loss == "after final") verifier = false
            run()
            if (loss == "enqueue") assertEquals("cancelled", frames.last().getString("result"))
            else assertEquals("revoked", frames.last().getString("authorization"))
            assertFalse(protected)
            verifier = true
            callback(approval())
            run()
            assertTrue(loss, calls.isEmpty())
        }
    }

    @Test fun approvalEnqueueCannotRaceTheFinalBindingCheck() = withRig {
        open()
        sent = { if (it.optString("authorization") == "approved") targetMatches = false; true }
        callbacks.single()(approval())
        run()
        assertTrue(calls.isEmpty())
        assertEquals("cancelled", frames.last().getString("result"))
    }

    @Test fun cancellationCannotOvertakeAnInFlightReadReadyOrWriteApproval() {
        for (mode in PhoneToolMode.entries) for (outcome in listOf("sent", "refused", "exception")) withRig {
            val wire = mutableListOf<String>()
            val read = mode == PhoneToolMode.READ
            if (read) request = "미디어 음량 알려 줘" else open()
            val boundary = if (read) "read" else "approved"
            sent = { frame ->
                val value = frame.optString("authorization", frame.optString("result"))
                if (value == boundary) {
                    control.foreground(1, false)
                    run() // Let cancellation and cleanup run before this enqueue returns.
                    assertTrue("no terminal before $boundary", wire.isEmpty())
                    if (outcome == "exception") throw IllegalStateException("not queued")
                }
                if (value == boundary && outcome == "refused") false else wire.add(value)
            }
            if (read) control.phoneOffer(event.copy(mode = mode)) else callbacks.single()(approval())
            run()
            val expected = if (outcome == "sent") listOf(boundary, "cancelled") else listOf("revoked")
            assertEquals("$mode $outcome", expected, wire)
            assertTrue(calls.isEmpty())
            assertTrue(answers.isEmpty())
            assertFalse(control.blocksCast)
        }
    }

    @Test fun theExecutionClockIncludesThePostFrameRecheckForBothModes() {
        for (mode in PhoneToolMode.entries) for (duration in listOf(99_999L, 100_000L, 110_000L)) withRig {
            val read = mode == PhoneToolMode.READ
            if (read) request = "미디어 음량 알려 줘" else open()
            result = if (read) ToolResult.Answer("private") else ToolResult.Verified(ToolResult.Evidence.CALLBACK)
            sent = {
                if (it.optString("authorization") == (if (read) "read" else "approved")) {
                    onRecheck = { now += 20_000; onRecheck = {} }
                }
                true
            }
            onExecute = { now += duration }
            if (read) control.phoneOffer(event.copy(mode = mode)) else callbacks.single()(approval())
            run()
            assertSame(prepared, calls.single())
            val timely = duration < 100_000L
            val completion = frames.single { it.getString("type") == "phone_completion" }
            assertEquals("$mode $duration", if (timely) "verified" else "unverified", completion.getString("result"))
            assertEquals(if (timely) listOf(result) else emptyList(), answers)
        }
    }

    @Test fun approvalDoesNotExtendConsentWhileTheTargetIsRechecked() = withRig {
        open()
        now += 29_999
        sent = {
            if (it.optString("authorization") == "approved") onRecheck = { now++ }
            true
        }
        callbacks.single()(approval())
        run()
        assertEquals("approved", frames[1].getString("authorization"))
        assertEquals("cancelled", frames.last().getString("result"))
        assertTrue(calls.isEmpty())
    }

    @Test fun substitutedBoundCommandAndPlaybackFailureRevokeBeforeReadiness() {
        for (change in listOf<PhoneArgs.Sms.() -> PhoneArgs.Sms>(
            { copy(subscriptionId = 38) }, { copy(number = "01012345679") }, { copy(text = "교체") },
        )) withRig {
            replace = { PhoneCommand(it.tool, change(it.args as PhoneArgs.Sms), it.target, it.proposal) }
            start()
            assertEquals("", utterance)
            assertEquals("revoked", frames.single().getString("authorization"))
            assertTrue(calls.isEmpty())
        }
        for (playback in listOf(false, true)) withRig {
            start()
            played.complete(playback)
            quiet.complete(false)
            run()
            assertEquals("revoked", frames.single().getString("authorization"))
            assertNull(input)
            assertFalse(protected)
        }
    }

    @Test fun playbackRequiresAudibleMatchingDoneAfterAllPcmAndLatchesEveryFault() {
        for (fault in listOf("none", "pending", "silent", "early", "wrong", "stop", "mute", "no start", "late error")) {
            var time = 0L
            var audible = true
            var pending = true
            val proof = PhonePlayback("nonce:utterance", { time }, { audible }, { pending })
            proof.synthesis("nonce:utterance", 24_000, android.media.AudioFormat.ENCODING_PCM_16BIT, 1)
            if (fault != "no start") proof.start("nonce:utterance")
            val pcm = ByteArray(48_000)
            if (fault != "silent") pcm.fill(10)
            proof.samples("nonce:utterance", pcm)
            time = if (fault == "early") 999 else 1_000
            if (fault == "stop") proof.fail()
            pending = fault == "pending"
            audible = fault != "mute"
            proof.done(if (fault == "wrong") "other:utterance" else "nonce:utterance")
            if (fault == "late error") proof.fail()
            audible = true
            pending = false
            assertEquals(fault, fault == "none", kotlinx.coroutines.runBlocking { proof.await() })
        }
    }

    @Test fun replacementNeverAcceptsThePreviousListenerOrItsLateFinal() = withRig {
        open()
        val previous = callbacks.single()
        val previousInput = checkNotNull(input)
        control.phoneOffer(event.copy(id = "replacement", nonce = "fresh"))
        run()
        assertEquals("fresh", frames.last().getString("nonce"))
        assertEquals("phone_ready", frames.last().getString("type"))
        previousInput.push(shortArrayOf(1), 1)
        previous(approval())
        run()
        assertTrue(calls.isEmpty())
        checkNotNull(input).push(shortArrayOf(1), 1)
        run()
        assertEquals(1, calls.size)
    }

    @Test fun aBlockedBackgroundBindingCheckCannotHoldTheDecisionOpenPastTheDeadline() = withRig {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val listening = CountDownLatch(1)
        val workers = java.util.concurrent.Executors.newSingleThreadExecutor()
        val started = java.util.concurrent.atomic.AtomicBoolean()
        val block = java.util.concurrent.atomic.AtomicBoolean()
        val runtime = object : PhoneRuntime by this {
            override suspend fun prepare(command: PhoneCommand) = PhoneRuntime.Prepared(command, {
                if (block.get() && started.compareAndSet(false, true)) {
                    entered.countDown()
                    check(release.await(5, java.util.concurrent.TimeUnit.SECONDS))
                }
                true
            }) { error("expired decision") }
        }
        val prompt = object : PhonePrompt {
            override suspend fun play(utterance: String, text: String) = true
            override fun valid() = true
            override fun stop() = Unit
        }
        val approval = PhoneApproval(
            control, scope, workers.asCoroutineDispatcher(), dispatcher, { clock.currentTime }, { true },
            { "device" }, { true }, { _, _ -> listening.countDown(); true }, runtime, this, { prompt },
            { error("unexpected refusal") },
        )
        now = 0
        quiet.complete(true)
        approval.offer(event)
        try {
            assertTrue(listening.await(2, java.util.concurrent.TimeUnit.SECONDS))
            val barrier = CountDownLatch(1)
            workers.execute { barrier.countDown() }
            assertTrue(barrier.await(2, java.util.concurrent.TimeUnit.SECONDS))
            assertEquals(PhoneApproval.State.LISTENING, approval.state)
            block.set(true)
            clock.advanceTimeBy(101)
            assertTrue(entered.await(2, java.util.concurrent.TimeUnit.SECONDS))
            clock.advanceTimeBy(30_000)
            assertEquals(PhoneApproval.State.REVOKED, approval.state)
        } finally {
            release.countDown()
            approval.revoke()
            workers.shutdown()
            assertTrue(workers.awaitTermination(2, java.util.concurrent.TimeUnit.SECONDS))
        }
    }

    @Test fun blockedPreparedCurrentDoesNotBlockRevocationOrLatePublish() = withRig {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val at = now
        var executions = 0
        var published = 0
        val runtime = object : PhoneRuntime {
            override fun available() = true
            override fun takeOriginal(offer: PhoneToolOffer) =
                PhoneFinal("미디어 음량 알려 줘", PhoneFinal.Source.OWNER_HOLD, at - 500, at - 10)
            override suspend fun prepare(command: PhoneCommand) = PhoneRuntime.Prepared(command, {
                entered.countDown()
                check(release.await(5, java.util.concurrent.TimeUnit.SECONDS))
                true
            }) {
                executions++
                ToolResult.Answer("private")
            }
            override fun listen(final: (PhoneFinal) -> Unit): PhoneListener? = null
            override fun localResult(result: ToolResult) { published++ }
        }
        val approval = PhoneApproval(
            control, scope, dispatcher, dispatcher, { now }, { true }, { "handset" }, { true },
            { _, _ -> true }, runtime, null, null, { error("unexpected refusal") },
        )
        val worker = thread {
            approval.offer(event.copy(mode = PhoneToolMode.READ))
            run()
        }
        try {
            assertTrue(entered.await(2, java.util.concurrent.TimeUnit.SECONDS))
            val canceller = thread { approval.revoke() }
            try {
                canceller.join(2_000)
                assertFalse(canceller.isAlive)
            } finally {
                release.countDown()
                canceller.join(2_000)
            }
            worker.join(2_000)
            assertFalse(worker.isAlive)
            run()
            assertEquals(0, executions)
            assertEquals(0, published)
        } finally {
            release.countDown()
            worker.join(2_000)
        }
    }

    @Test fun oppositeModeReplayRevokesLocalDecisionAndRejectsLateFinal() = withRig {
        open()
        val late = callbacks.single()
        control.phoneOffer(event.copy(mode = PhoneToolMode.READ))
        run()
        late(approval())
        run()
        assertTrue(calls.isEmpty())
        assertEquals("revoked", frames.last().getString("authorization"))
    }

    @Test fun anOutageObservedDuringTakeOriginalCannotExecuteTheStaleFinal() {
        val clock = TestCoroutineScheduler()
        val dispatcher = StandardTestDispatcher(clock)
        val scope = CoroutineScope(dispatcher)
        val frames = mutableListOf<JSONObject>()
        var now = 50_000L
        var epoch = 0L
        var executions = 0
        val runtime = object : PhoneRuntime {
            override fun available() = true
            override fun verificationEpoch() = epoch
            override fun takeOriginal(offer: PhoneToolOffer): PhoneFinal {
                val final = PhoneFinal("미디어 음량 알려 줘", PhoneFinal.Source.OWNER_HOLD, now - 500, now - 10)
                epoch++ // An audio callback observes a brief outage while this offer is being accepted.
                return final
            }
            override suspend fun prepare(command: PhoneCommand): PhoneRuntime.Preparation =
                PhoneRuntime.Prepared(command, { true }) {
                    executions++
                    ToolResult.Answer("private")
                }
            override fun listen(final: (PhoneFinal) -> Unit): PhoneListener? = null
            override fun localResult(result: ToolResult) = Unit
        }
        val approval = PhoneApproval(
            Any(), scope, dispatcher, dispatcher, { now }, { true }, { "handset" }, { true },
            { _, text -> frames.add(JSONObject(text)); true }, runtime, null, null, { error("unexpected refusal") },
        )
        try {
            approval.offer(PhoneToolOffer("id", "nonce", PhoneToolMode.READ, 5L))
            dispatcher.scheduler.runCurrent()
            assertEquals(0, executions)
            assertEquals(listOf("phone_approval"), frames.map { it.getString("type") })
            assertEquals("revoked", frames.single().getString("authorization"))
        } finally {
            scope.cancel()
        }
    }
}
