package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.voice.ServerEvent
import io.github.yhzion.velody.voice.WireCodec
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit.SECONDS
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class LookupSessionTest {
    private val fixtures = mutableListOf<TaskFixture>()
    private val samples = mutableListOf<PhoneQuery>()
    private val question = "배터리 몇 퍼센트야?"
    private val marker = "배터리가 74% 남았어요."
    private val fact = PhoneFact(marker, true)

    private fun fixture(io: CoroutineDispatcher = Dispatchers.Unconfined, read: () -> PhoneFact = { fact }) =
        TaskFixture(io) { samples.add(it); read() }.also { fixtures.add(it) }

    @After
    fun close() = fixtures.forEach { it.scope.cancel() }

    private fun TaskFixture.frames() = gateway.map { (origin, frame) ->
        origin to frame.keys().asSequence().associateWith { frame.get(it) }
    }

    private fun done(id: String, link: Long = 8L) = link to mapOf("type" to "android_lookup_done", "id" to id)
    private fun grant(link: Long = 8L) = link to mapOf("type" to "android_lookup_done", "id" to "read", "speak" to true)
    private fun answerFrame(link: Long = 8L) = link to mapOf("type" to "android_task_answer", "id" to "read", "text" to marker)

    private fun TaskFixture.optIn() {
        front()
        welcome()
        readAloud = true
    }

    @Test
    fun originalQuestionsUseTheSameSingleLocalReadWithOrWithoutAPeerAndTypedSendsNothing() {
        val queries = mapOf(
            "벨로디야, 다음 알람 언제야?" to PhoneQuery.NEXT_ALARM,
            "내일 첫 알람이 몇 시인지 알려 줘" to PhoneQuery.TOMORROW_ALARM,
            question to PhoneQuery.BATTERY,
            "충전 중이야?" to PhoneQuery.CHARGING,
            "내장 저장 공간 얼마나 남았어?" to PhoneQuery.STORAGE,
        )
        for (peer in listOf(false, true)) for ((text, expected) in queries) with(fixture()) {
            samples.clear()
            local = peer
            control.foreground(1, true)
            lookup(text)
            lookup(text)
            assertEquals(listOf(expected), samples)
            assertEquals(marker, control.lookupAnswer.value)
            assertNull(control.panel.value)
            assertNull(control.takeOffer(1))
            assertTrue(control.open())
            assertNull(control.lookupAnswer.value)
            welcome()
            readAloud = true
            val form = view
            control.offer(form, text)
            control.offer(form, text)
            assertNull(control.panel.value)
            assertEquals(marker, control.lookupAnswer.value)
            assertEquals(listOf(expected, expected), samples)
            assertEquals(listOf(done("read")), frames())
            assertTrue(audio.isEmpty() && calls.isEmpty())
        }
    }

    @Test
    fun onlyTheMarkedReadCanSampleAndNeitherDirectionConvertsAnAction() = with(fixture()) {
        optIn()
        control.open()
        val form = view
        val wire = """{"type":"android_task","id":"old","action":"start","text":"$question"}"""
        val event = WireCodec.decodeServerEvent(wire, link) as ServerEvent.AndroidTask
        repeat(2) { control.draft(event) }
        assertSame(form, view)
        assertEquals(listOf(link to mapOf("type" to "android_task_state", "id" to "old", "state" to "declined")), frames())
        control.dismiss(form)
        for ((index, text) in listOf("시계 앱 열어 줘", "배터리 오래 쓰는 법은?", "알람 어떻게 설정해?").withIndex()) {
            lookup(text, "skip$index")
            assertEquals(done("skip$index"), frames().last())
            assertNull(control.lookupAnswer.value)
            assertNull(control.panel.value)
        }
        for ((index, text) in listOf("배터리 알려 줘, 다른 폰 거", "시계 앱 알람 목록 보여 줘", "배터리 알려 주고 알람 설정해 줘").withIndex()) {
            lookup(text, "limit$index")
            assertEquals(done("limit$index"), frames().last())
            val line = checkNotNull(control.lookupAnswer.value)
            assertTrue(line.length in 1..300 && '없' in line && marker !in line)
            assertNull(control.panel.value)
            control.invalidateLookup()
        }
        assertEquals(7, gateway.size)
        assertTrue(samples.isEmpty() && calls.isEmpty() && audio.isEmpty())
        draft(text = "시계 앱 열어 줘")
        assertEquals("시계 앱 열어 줘", take().text)
    }

    @Test
    fun submittedFormAloneCanWaitForFocusAndOnlyWithinItsOriginalOwnerAndDeadline() {
        for (edge in listOf("focus", "timeout", "pause", "other", "rebind")) with(fixture()) {
            samples.clear()
            optIn()
            control.open()
            control.foreground(1, false)
            control.offer(view, question)
            assertNull(control.panel.value)
            control.foreground(1, false)
            lookup(question, "covered")
            assertTrue(samples.isEmpty())
            advanceLookup(1_999)
            when (edge) {
                "timeout" -> advanceLookup(1)
                "pause" -> control.pause(1)
                "other" -> control.foreground(2, true)
                "rebind" -> control.bind(++link)
            }
            front()
            front()
            assertEquals(edge, if (edge == "focus") listOf(PhoneQuery.BATTERY) else emptyList(), samples)
            assertEquals(if (edge == "focus") marker else null, control.lookupAnswer.value)
            assertEquals(listOf(done("covered")), frames())
            assertTrue(audio.isEmpty() && calls.isEmpty())
        }
    }

    @Test
    fun queuedWorkCountsAgainstTheDeadlineAndTheVisibleClockStartsAtPublication() {
        val queue = TestCoroutineScheduler()
        with(fixture(StandardTestDispatcher(queue))) {
            front()
            lookup(question, "queued")
            advanceLookup(2_000)
            assertEquals(listOf(done("queued")), frames())
            queue.runCurrent()
            assertTrue(samples.isEmpty())
            lookup(question, "timely")
            advanceLookup(1_999)
            assertNull(control.lookupAnswer.value)
            queue.runCurrent()
            assertEquals(marker, control.lookupAnswer.value)
            advanceLookup(7_999)
            assertTrue(control.lookupVisible(1, marker))
            assertFalse(control.lookupVisible(2, marker))
            advanceLookup(1)
            assertNull(control.lookupAnswer.value)
            assertFalse(control.blocksCast)
            lookup(question, "expired")
            elapsedOffset += 2_000 // Timer callback has not run yet.
            queue.runCurrent()
            assertEquals(listOf(PhoneQuery.BATTERY), samples)
            assertNull(control.lookupAnswer.value)
            assertEquals(listOf(done("queued"), done("timely"), done("expired")), frames())
        }
    }

    @Test
    fun aLateReturnCannotBeatADelayedTimeoutCallback() {
        lateinit var f: TaskFixture
        f = fixture { f.elapsedOffset += 2_000; fact }
        f.optIn()
        f.lookup(question)
        assertEquals(listOf(PhoneQuery.BATTERY), samples)
        assertNull(f.control.lookupAnswer.value)
        f.advanceLookup(2_000)
        assertEquals(listOf(done("read")), f.frames())
        assertTrue(f.audio.isEmpty())
    }

    @Test
    fun stalledOffThreadReadCannotHoldTheTimerQueueAnotherReadOrBlockAnOrdinaryTask() {
        val executor = Executors.newSingleThreadExecutor()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        var worker: Thread? = null
        var locked = true
        lateinit var f: TaskFixture
        executor.asCoroutineDispatcher().use { dispatcher ->
            f = fixture(dispatcher) {
                worker = Thread.currentThread()
                locked = Thread.holdsLock(f.control)
                entered.countDown()
                check(release.await(10, SECONDS))
                fact
            }
            with(f) {
                try {
                    front()
                    lookup(question)
                    assertTrue(entered.await(5, SECONDS))
                    assertFalse(locked || worker === Thread.currentThread())
                    advanceLookup(1_999)
                    lookup(question)
                    assertTrue(gateway.isEmpty())
                    lookup(question, "busy")
                    advanceLookup(1)
                    lookup(question, "still-busy")
                    assertEquals(listOf(done("busy"), done("read"), done("still-busy")), frames())
                    control.open()
                    control.reviewStart(view, invitation, false, "메일 앱 열어 줘")
                    answer = { RideStatus(0, 1, 1, "running") }
                    control.confirm(view)
                    answer = { RideStatus(0, 2, 2, "verified") }
                    tick()
                    assertTrue(view.finished)
                    assertEquals(listOf("start:메일 앱 열어 줘", "status", "close"), calls)
                    control.dismiss(view)
                } finally {
                    release.countDown()
                }
                executor.submit {}.get(5, SECONDS)
                assertEquals(listOf(PhoneQuery.BATTERY), samples)
                assertNull(control.lookupAnswer.value)
                assertEquals(5, gateway.size)
                lookup(question, "fresh")
                executor.submit {}.get(5, SECONDS)
                assertEquals(2, samples.size)
                assertEquals(done("fresh"), frames().last())
                assertEquals(marker, control.lookupAnswer.value)
            }
        }
    }

    @Test
    fun aRacingUnapprovedDraftCannotDisplaceAnUnansweredLookup() {
        val queue = TestCoroutineScheduler()
        with(fixture(StandardTestDispatcher(queue))) {
            front()
            lookup(question)
            repeat(2) { draft(id = "racing", text = "시계 앱 열어 줘") }
            assertNull(control.panel.value)
            assertNull(control.takeOffer(1))
            queue.runCurrent()
            assertEquals(marker, control.lookupAnswer.value)
            val declined = link to mapOf("type" to "android_task_state", "id" to "racing", "state" to "declined")
            assertEquals(listOf(declined, done("read")), frames())
            assertTrue(calls.isEmpty() && audio.isEmpty())
        }
    }

    @Test
    fun coveredOrLockedOffersAndPreSamplingInterruptionsNeverWakeUpOnRestore() {
        val queue = TestCoroutineScheduler()
        with(fixture(StandardTestDispatcher(queue))) {
            lookup(question, "absent")
            control.foreground(1, false)
            lookup(question, "covered")
            front()
            lookupReady = false
            lookup(question, "locked")
            lookupReady = true
            lookup(question, "lost")
            lookupReady = false
            queue.runCurrent()
            lookupReady = true
            lookup(question, "interrupted")
            control.invalidateLookup()
            front()
            queue.runCurrent()
            lookup(question, "manual")
            control.open()
            val form = view
            queue.runCurrent()
            assertSame(form, view)
            assertEquals(listOf("absent", "covered", "locked", "lost", "interrupted", "manual").map { done(it) }, frames())
            assertTrue(samples.isEmpty())
            assertNull(control.lookupAnswer.value)
        }
    }

    @Test
    fun interruptedWorkerCannotReturnAcrossAnOwnerPermissionOrOriginChange() {
        for (edge in listOf("pause", "focus", "owner", "locked", "privacy", "rebind", "disconnect", "off")) {
            lateinit var f: TaskFixture
            f = fixture {
                when (edge) {
                    "pause" -> { f.control.pause(1); f.front() }
                    "focus" -> { f.control.foreground(1, false); f.front() }
                    "owner" -> { f.control.foreground(2, true); f.front() }
                    "locked" -> f.lookupReady = false
                    "privacy" -> f.control.invalidateLookup()
                    "rebind" -> f.control.bind(++f.link)
                    "disconnect" -> { f.link = 0L; f.control.linkLost() }
                    "off" -> f.control.close()
                }
                fact
            }
            f.optIn()
            f.lookup(question, origin = 7L)
            f.lookup(question)
            assertNull(edge, f.control.lookupAnswer.value)
            assertTrue(f.audio.isEmpty())
            if (edge in setOf("rebind", "disconnect", "off")) assertTrue(f.gateway.isEmpty())
            else assertEquals(listOf(done("read")), f.frames())
        }
        assertEquals(8, samples.size)
    }

    @Test
    fun existingAndRacingCastsWinWithoutSamplingOrStoppingAndRemovalIsProtected() = with(fixture()) {
        optIn()
        readAloud = false
        val native = Any()
        val page = Any()
        assertTrue(control.casting(native, true))
        assertTrue(control.casting(page, true))
        lookup(question, "both")
        assertFalse(control.blocksCast)
        control.casting(native, false)
        lookup(question, "page")
        assertFalse(control.blocksCast)
        assertTrue(samples.isEmpty())
        control.casting(page, false)
        var heldBeforeDraw = false
        scope.launch {
            control.lookupAnswer.filterNotNull().first()
            heldBeforeDraw = control.blocksCast && !control.casting(native, true)
        }
        lookup(question, "shown")
        assertTrue(heldBeforeDraw)
        control.lookupAttached()
        advanceLookup(8_000)
        assertNull(control.lookupAnswer.value)
        assertFalse(control.casting(page, true))
        lookup(question, "removing")
        control.lookupDetached()
        assertTrue(control.casting(native, true))
        assertEquals(listOf("both", "page", "shown", "removing").map { done(it) }, frames())
        assertEquals(listOf(PhoneQuery.BATTERY), samples)
    }

    @Test
    fun evenACastThatEndsDuringTheCallRetiresItsResult() {
        lateinit var f: TaskFixture
        f = fixture {
            assertTrue(f.control.casting(this, true))
            f.control.casting(this, false)
            fact
        }
        f.optIn()
        f.lookup(question)
        assertNull(f.control.lookupAnswer.value)
        assertEquals(listOf(done("read")), f.frames())
        assertEquals(listOf(PhoneQuery.BATTERY), samples)
        assertFalse(f.control.blocksCast)
    }

    @Test
    fun noPartialOrLateSpeechPermissionCanAuthorizeTheFact() {
        for (gate in listOf("consent", "welcome", "route")) for (initial in listOf(false, true)) {
            lateinit var f: TaskFixture
            fun set(on: Boolean) {
                when (gate) {
                    "consent" -> f.readAloud = on
                    "welcome" -> f.welcome(on)
                    "route" -> f.privateRoute = on
                }
            }
            f = fixture { set(!initial); fact }
            f.optIn()
            set(initial)
            f.lookup(question)
            assertEquals(marker, f.control.lookupAnswer.value)
            assertEquals(listOf(done("read")), f.frames())
            assertTrue(f.audio.isEmpty())
        }
        lateinit var f: TaskFixture
        f = fixture { f.welcome(false); f.welcome(); fact }
        f.optIn()
        f.lookup(question)
        assertEquals(listOf(done("read")), f.frames())
        assertEquals(7, samples.size)
    }

    @Test
    fun failuresStaleDatesAndInvalidOrUnspeakableFactsCannotGrantAudio() {
        for (case in 0..4) with(fixture {
            when (case) {
                0 -> throw SecurityException(marker)
                1 -> PhoneFact(marker, true) { false }
                2 -> PhoneFact(marker + "가".repeat(300), true)
                3 -> PhoneFact("$marker\n가", true)
                else -> PhoneFact("정확한 시각은 알 수 없어요.", false)
            }
        }) {
            optIn()
            lookup(question)
            val line = checkNotNull(control.lookupAnswer.value)
            assertTrue(marker !in line && line.length in 1..300)
            assertTrue(audio.isEmpty())
            assertEquals(listOf(done("read")), frames())
        }
        assertEquals(5, samples.size)
    }

    @Test
    fun protectedGrantThenAnswerRequiresALaterMatchingEndAndActualDrainEvenAfterExpiry() = with(fixture()) {
        optIn()
        welcome(false, link - 1)
        val drain = Channel<Unit>()
        draining = drain
        sent = {
            assertEquals(listOf("protected"), audio)
            assertTrue(control.speaking.value)
            assertFalse(control.casting(this, true))
            if (it.getString("type") == "android_lookup_done") end("read")
        }
        lookup(question)
        lookup(question)
        assertEquals(listOf(grant(), answerFrame()), frames())
        control.lookupAttached()
        advanceLookup(8_000)
        control.lookupDetached()
        assertNull(control.lookupAnswer.value)
        end("wrong")
        end("read", link - 1)
        assertFalse(drain.trySend(Unit).isSuccess)
        assertEquals(listOf("protected"), audio)
        assertTrue(revoked.isEmpty())
        assertFalse(control.casting(this, true))
        end("read")
        assertFalse(control.casting(this, true))
        assertTrue(drain.trySend(Unit).isSuccess)
        assertEquals(listOf("protected", "drained"), audio)
        assertTrue(control.casting(this, true))
    }

    @Test
    fun expiryCannotMaskLossOfPrivacyAtDrawDetachOrTimeout() {
        for (edge in listOf("draw", "detach", "timer", "after")) with(fixture()) {
            optIn()
            lookup(question)
            control.lookupAttached()
            if (edge == "after") advanceLookup(8_000) else elapsedOffset += 8_000
            lookupReady = false
            when (edge) {
                "draw", "after" -> assertFalse(control.lookupVisible(1, marker))
                "detach" -> control.lookupDetached()
                "timer" -> advanceLookup(8_000)
            }
            advanceLookup(0)
            assertEquals(edge, listOf("protected", "interrupted"), audio)
            assertEquals(edge, listOf(link), revoked)
            assertFalse(control.casting(this, true))
        }
    }

    @Test
    fun invalidationCannotLetACastInBeforeTheLastDrawIsDetached() = with(fixture()) {
        front()
        lookup(question)
        control.lookupAttached()
        var draws = 0
        control.drawLookup(1, marker) {
            draws++
            assertTrue(Thread.holdsLock(control))
            control.invalidateLookup()
            assertFalse(control.casting(this, true))
        }
        control.drawLookup(1, marker) { draws++ }
        assertEquals(1, draws)
        assertFalse(control.casting(this, true))
        control.lookupDetached()
        assertTrue(control.casting(this, true))
    }

    @Test
    fun coverHushesEvenAfterTheLineExpiresAndRevokesOutsideTheMonitorWithoutFreeingTheCast() = with(fixture()) {
        optIn()
        val drain = Channel<Unit>()
        draining = drain
        var locked = true
        onRevoke = {
            locked = Thread.holdsLock(control)
            link = 0L
            control.linkLost()
        }
        lookup(question)
        advanceLookup(8_000)
        control.foreground(1, false)
        control.invalidateLookup()
        assertEquals(listOf("protected", "interrupted"), audio)
        assertTrue(control.blocksCast)
        advanceLookup(0)
        assertFalse(locked)
        assertEquals(listOf(8L), revoked)
        assertFalse(control.casting(this, true))
        assertTrue(drain.trySend(Unit).isSuccess)
        assertTrue(control.casting(this, true))
    }

    @Test
    fun reentrantPrivacyLossOrFailedPrivateEnqueueDoesNotRetryOrTrustAnEarlyEnd() {
        for (edge in listOf("done", "answer", "private", "consent", "welcome", "focus")) with(fixture()) {
            optIn()
            if (edge == "done") online = false
            sent = {
                if (it.getString("type") == "android_lookup_done") when (edge) {
                    "answer" -> online = false
                    "private" -> privateRoute = false
                    "consent" -> readAloud = false
                    "welcome" -> welcome(false)
                    "focus" -> control.foreground(1, false)
                    else -> Unit
                } else end("read")
            }
            lookup(question)
            end("read")
            advanceLookup(0)
            val expected = if (edge == "answer") listOf(grant(), answerFrame()) else listOf(grant())
            assertEquals(edge, expected, frames())
            assertEquals(listOf("protected", "interrupted"), audio)
            assertEquals(listOf(link), revoked)
            assertTrue(control.speaking.value)
            control.bind(++link)
            assertEquals(listOf("protected", "interrupted", "drained"), audio)
            assertFalse(control.blocksCast)
        }
    }

    @Test
    fun anOldFailedSendCannotRevokeTheReplacementEvenWhenItReusesTheId() {
        val queue = TestCoroutineScheduler()
        with(fixture(StandardTestDispatcher(queue))) {
            optIn()
            online = false
            sent = {
                sent = {}
                online = true
                control.bind(++link)
                welcome()
                lookup(question)
            }
            lookup(question)
            queue.runCurrent()
            advanceLookup(0)
            assertEquals(listOf(grant(), grant(9L), answerFrame(9L)), frames())
            assertTrue(revoked.isEmpty())
            end("read", 8L)
            assertTrue(control.speaking.value)
            end("read")
            assertFalse(control.speaking.value)
            assertEquals(marker, control.lookupAnswer.value)
        }
    }

    @Test
    fun watchdogCannotFreeTheCastAndAnInterruptedDrainCannotRevokeANewLine() = with(fixture()) {
        optIn()
        lookup(question)
        advanceLookup(8_000)
        assertTrue(deadlines.trySend(Unit).isSuccess)
        assertEquals(listOf(link), revoked)
        assertFalse(control.casting(this, true))
        val drain = Channel<Unit>()
        draining = drain
        control.bind(++link)
        control.invalidateLookup()
        advanceLookup(0)
        assertEquals(listOf(8L), revoked)
        assertTrue(control.blocksCast)
        assertTrue(drain.trySend(Unit).isSuccess)
        assertFalse(control.blocksCast)
    }

    @Test
    fun onlyLookupAudioIsInterruptedOnPrivacyLoss() = with(fixture()) {
        optIn()
        draft(text = "시계 앱 열어 줘")
        answer = { RideStatus(0, 1, 1, "reply", "시계 앱을 열었어요.") }
        approve(take())
        control.dismiss(view)
        control.invalidateLookup()
        control.pause(1)
        advanceLookup(10_000)
        assertEquals(listOf("protected"), audio)
        assertTrue(revoked.isEmpty())
        assertFalse(control.casting(this, true))
        end()
        assertEquals(listOf("protected", "drained"), audio)
        assertTrue(control.casting(this, true))
    }

    @Test
    fun privacyLossDuringLookupDrainHushesTheTailWithoutRevokingAfterEnd() = with(fixture()) {
        optIn()
        val drain = Channel<Unit>()
        draining = drain
        lookup(question)
        val wire = """{"type":"android_task_speech_end","id":"read"}"""
        control.speechEnd(WireCodec.decodeServerEvent(wire, link) as ServerEvent.TaskSpeechEnd)
        control.invalidateLookup()
        advanceLookup(0)
        assertEquals(listOf("protected", "interrupted"), audio)
        assertTrue(revoked.isEmpty())
        assertFalse(control.casting(this, true))
        assertTrue(drain.trySend(Unit).isSuccess)
        assertTrue(control.casting(this, true))
    }

    private fun TaskFixture.probe(id: String) {
        val panel = view
        val before = calls.toList()
        val sent = frames()
        lookup(question, id)
        assertSame(id, panel, view)
        assertEquals(before, calls)
        assertEquals(sent + done(id), frames())
        assertNull(control.lookupAnswer.value)
        assertTrue(samples.isEmpty())
    }

    @Test
    fun voiceCannotDisturbAFormPendingLaunchHiddenTaskGuideCancelOrFinishedResult() = with(fixture()) {
        optIn()
        control.open()
        probe("typing")
        val action = "시계 앱 열어 줘"
        control.offer(view, action)
        probe("offered")
        val once = take()
        probe("pending")
        answer = { RideStatus(0, 1, 1, "running") }
        approve(once)
        control.sheetClosed(view)
        assertFalse(view.visible)
        probe("hidden")
        control.reviewGuide(view, "평일만")
        probe("guide")
        answer = { RideStatus(1, 2, 2, "running") }
        control.confirm(view)
        control.reviewCancel(view)
        probe("cancel")
        answer = { RideStatus(1, 3, 2, "cancelled") }
        control.confirm(view)
        assertTrue(view.finished)
        probe("finished")
        assertEquals(listOf("start:$action", "guide:0:평일만", "cancel", "close"), calls)
        assertEquals(listOf("active", "cancelled"), gateway.mapNotNull { it.second.opt("state") })
    }

    @Test
    fun deliberateRemoteQuestionKeepsItsInvitationAndRequiresItsOwnApproval() = with(fixture()) {
        optIn()
        control.open()
        control.reviewStart(view, remoteInvitation, true, question)
        val reviewed = view
        assertEquals(remoteTarget, reviewed.target)
        assertEquals(question, reviewed.review?.text)
        assertTrue(reviewed.remote)
        assertTrue(calls.isEmpty())
        probe("review")
        answer = { RideStatus(0, 1, 1, "reply", "검토 결과") }
        repeat(2) { control.confirm(reviewed) }
        assertEquals(listOf("start:$question", "close"), calls)
        assertEquals(listOf("active", "reply"), gateway.drop(1).map { it.second.getString("state") })
        assertTrue(samples.isEmpty() && audio.isEmpty())
    }
}
